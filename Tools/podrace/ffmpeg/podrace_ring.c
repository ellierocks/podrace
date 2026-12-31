/*
 * Podrace's pictures, read where a game left them.
 *
 * This file is added to FFmpeg's libavformat by Tools/podrace/build-ffmpeg.sh in Podrace's source, and is
 * under the licence FFmpeg's own files are under:
 *
 * FFmpeg is free software; you can redistribute it and/or
 * modify it under the terms of the GNU Lesser General Public
 * License as published by the Free Software Foundation; either
 * version 2.1 of the License, or (at your option) any later version.
 *
 * FFmpeg is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 * Lesser General Public License for more details.
 *
 * You should have received a copy of the GNU Lesser General Public
 * License along with FFmpeg; if not, write to the Free Software
 * Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA 02110-1301 USA
 */

/*
 * A game that plays for a video writes each picture (NV12) into a slot of a file that it and the launcher
 * have mapped (Launcher/podrace/src/video_ring.rs). Given to FFmpeg through a pipe, every picture was copied
 * into the pipe and out of it again, megabytes at a time and hundreds of times a second. This reader maps the
 * same file, so the encoder reads a picture from where the game wrote it.
 *
 * The launcher says what to read on this program's input, eight bytes at a time, both numbers little-endian:
 *
 *     u32 slot    which slot the picture is in, or 0xFFFFFFFF if the picture itself follows these eight bytes
 *     u32 count   how many frames show it
 *
 * When nothing in this program reads a slot's picture any more, the slot's number is written to the output as
 * one byte, once for every eight bytes that named it. Until then the game must not write there. With
 * -ring_copy 1 the picture is copied here first and the byte is written at once: for an encoder that keeps
 * pictures for longer than a game has slots to spare.
 */

#include "config.h"
#include "config_components.h"

#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <string.h>
#include <sys/stat.h>
#if HAVE_UNISTD_H
#include <unistd.h>
#endif
#if HAVE_IO_H
#include <io.h>
#endif
#if HAVE_MMAP
#include <sys/mman.h>
#elif HAVE_MAPVIEWOFFILE
#include <windows.h>
#endif

#include "libavutil/buffer.h"
#include "libavutil/file_open.h"
#include "libavutil/imgutils.h"
#include "libavutil/intreadwrite.h"
#include "libavutil/mem.h"
#include "libavutil/opt.h"
#include "avformat.h"
#include "demux.h"
#include "internal.h"

#ifdef _WIN32
#undef stat
#undef fstat
#define stat  _stat64
#define fstat _fstat64
#endif

#define PICTURE_FOLLOWS UINT32_MAX

typedef struct RingContext {
    const AVClass *class;
    char *ring;
    int width, height;
    AVRational framerate;
    int copy;

    /* The whole file as it is mapped. Every picture that is lent keeps it mapped. */
    AVBufferRef *map;
    int picture_size;
    uint32_t slots;
    /* What the next packets are of, and how many more of them. */
    AVBufferRef *picture;
    uint32_t left;
    int64_t frame;
} RingContext;

typedef struct Lent {
    AVBufferRef *map;
    uint8_t slot;
} Lent;

static void say_free(uint8_t slot)
{
#ifdef _WIN32
    _write(1, &slot, 1);
#else
    while (write(1, &slot, 1) < 0 && errno == EINTR)
        ;
#endif
}

static void unmap(void *opaque, uint8_t *data)
{
#if HAVE_MMAP
    munmap(data, (size_t)(uintptr_t)opaque);
#elif HAVE_MAPVIEWOFFILE
    UnmapViewOfFile(data);
#endif
}

static void give_back(void *opaque, uint8_t *data)
{
    Lent *lent = opaque;
    say_free(lent->slot);
    av_buffer_unref(&lent->map);
    av_free(lent);
}

static int map_ring(AVFormatContext *ctx)
{
#if HAVE_MMAP || HAVE_MAPVIEWOFFILE
    RingContext *s = ctx->priv_data;
    struct stat st;
    void *start;
    size_t size;
    int fd = avpriv_open(s->ring, O_RDONLY);

    if (fd < 0)
        return AVERROR(errno);
    if (fstat(fd, &st) < 0) {
        int err = AVERROR(errno);
        close(fd);
        return err;
    }
    s->slots = FFMIN(st.st_size / s->picture_size, 255);
    if (!s->slots) {
        close(fd);
        return AVERROR_INVALIDDATA;
    }
    size = (size_t)s->slots * s->picture_size;
#if HAVE_MMAP
    /* Shared, so that what the game writes is what is read here. */
    start = mmap(NULL, size, PROT_READ, MAP_SHARED, fd, 0);
    close(fd);
    if (start == MAP_FAILED)
        return AVERROR(errno);
#else
    {
        HANDLE file = (HANDLE)_get_osfhandle(fd);
        HANDLE mapping = file == INVALID_HANDLE_VALUE ? NULL : CreateFileMapping(file, NULL, PAGE_READONLY, 0, 0, NULL);
        start = mapping ? MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, size) : NULL;
        if (mapping)
            CloseHandle(mapping);
        close(fd);
        if (!start)
            return AVERROR(EIO);
    }
#endif
    s->map = av_buffer_create(start, size, unmap, (void *)(uintptr_t)size, AV_BUFFER_FLAG_READONLY);
    if (!s->map) {
        unmap((void *)(uintptr_t)size, start);
        return AVERROR(ENOMEM);
    }
    return 0;
#else
    return AVERROR(ENOSYS);
#endif
}

static int ring_read_header(AVFormatContext *ctx)
{
    RingContext *s = ctx->priv_data;
    AVStream *st;
    int ret;

    if (!s->ring) {
        av_log(ctx, AV_LOG_ERROR, "No -ring to read from.\n");
        return AVERROR(EINVAL);
    }
    ret = av_image_check_size(s->width, s->height, 0, ctx);
    if (ret < 0)
        return ret;
    s->picture_size = av_image_get_buffer_size(AV_PIX_FMT_NV12, s->width, s->height, 1);
    if (s->picture_size <= 0)
        return AVERROR(EINVAL);
    ret = map_ring(ctx);
    if (ret < 0) {
        av_log(ctx, AV_LOG_ERROR, "Cannot map '%s': %s\n", s->ring, av_err2str(ret));
        return ret;
    }
#if HAVE_SETMODE
    setmode(1, O_BINARY);
#endif

    st = avformat_new_stream(ctx, NULL);
    if (!st)
        return AVERROR(ENOMEM);
    st->codecpar->codec_type = AVMEDIA_TYPE_VIDEO;
    st->codecpar->codec_id   = AV_CODEC_ID_RAWVIDEO;
    st->codecpar->format     = AV_PIX_FMT_NV12;
    st->codecpar->width      = s->width;
    st->codecpar->height     = s->height;
    avpriv_set_pts_info(st, 64, s->framerate.den, s->framerate.num);
    /* Nothing is read ahead to find these out (-find_stream_info 0): a picture read ahead is a slot kept. */
    st->avg_frame_rate = st->r_frame_rate = s->framerate;
    st->codecpar->bit_rate = av_rescale_q(s->picture_size, (AVRational){8, 1}, st->time_base);
    return 0;
}

/* Reads the next eight bytes and has `picture` be what they name. */
static int next_picture(AVFormatContext *ctx)
{
    RingContext *s = ctx->priv_data;
    uint8_t said[8];
    uint32_t slot;
    int ret = avio_read(ctx->pb, said, sizeof(said));

    if (ret == 0 || ret == AVERROR_EOF)
        return AVERROR_EOF;
    if (ret != sizeof(said))
        return ret < 0 ? ret : AVERROR_INVALIDDATA;
    slot    = AV_RL32(said);
    s->left = AV_RL32(said + 4);

    if (slot == PICTURE_FOLLOWS || s->copy) {
        s->picture = av_buffer_alloc(s->picture_size + AV_INPUT_BUFFER_PADDING_SIZE);
        if (!s->picture)
            return AVERROR(ENOMEM);
        memset(s->picture->data + s->picture_size, 0, AV_INPUT_BUFFER_PADDING_SIZE);
    }
    if (slot == PICTURE_FOLLOWS) {
        ret = avio_read(ctx->pb, s->picture->data, s->picture_size);
        if (ret != s->picture_size)
            return ret < 0 ? ret : AVERROR_INVALIDDATA;
    } else if (slot >= s->slots) {
        av_log(ctx, AV_LOG_ERROR, "There is no slot %u.\n", slot);
        return AVERROR_INVALIDDATA;
    } else if (s->copy) {
        memcpy(s->picture->data, s->map->data + (size_t)slot * s->picture_size, s->picture_size);
        say_free(slot);
    } else {
        Lent *lent = av_mallocz(sizeof(*lent));
        if (!lent)
            return AVERROR(ENOMEM);
        lent->slot = slot;
        lent->map  = av_buffer_ref(s->map);
        if (lent->map)
            s->picture = av_buffer_create(s->map->data + (size_t)slot * s->picture_size, s->picture_size,
                                          give_back, lent, AV_BUFFER_FLAG_READONLY);
        if (!s->picture) {
            av_buffer_unref(&lent->map);
            av_free(lent);
            return AVERROR(ENOMEM);
        }
    }
    return 0;
}

static int ring_read_packet(AVFormatContext *ctx, AVPacket *pkt)
{
    RingContext *s = ctx->priv_data;

    while (!s->left) {
        int ret;
        /* One that no frame shows goes straight back. */
        av_buffer_unref(&s->picture);
        ret = next_picture(ctx);
        if (ret < 0) {
            av_buffer_unref(&s->picture);
            s->left = 0;
            return ret;
        }
    }
    pkt->buf = av_buffer_ref(s->picture);
    if (!pkt->buf)
        return AVERROR(ENOMEM);
    pkt->data         = pkt->buf->data;
    pkt->size         = s->picture_size;
    pkt->stream_index = 0;
    pkt->flags       |= AV_PKT_FLAG_KEY;
    pkt->pts = pkt->dts = s->frame++;
    pkt->duration     = 1;
    if (!--s->left)
        av_buffer_unref(&s->picture);
    return 0;
}

static int ring_read_close(AVFormatContext *ctx)
{
    RingContext *s = ctx->priv_data;
    av_buffer_unref(&s->picture);
    av_buffer_unref(&s->map);
    return 0;
}

#define OFFSET(x) offsetof(RingContext, x)
#define DEC AV_OPT_FLAG_DECODING_PARAM
static const AVOption ring_options[] = {
    { "ring", "the file the game leaves its pictures in", OFFSET(ring), AV_OPT_TYPE_STRING, {.str = NULL}, 0, 0, DEC },
    { "video_size", "set frame size", OFFSET(width), AV_OPT_TYPE_IMAGE_SIZE, {.str = NULL}, 0, 0, DEC },
    { "framerate", "set frame rate", OFFSET(framerate), AV_OPT_TYPE_VIDEO_RATE, {.str = "60"}, 0, INT_MAX, DEC },
    { "ring_copy", "copy each picture and free its slot at once", OFFSET(copy), AV_OPT_TYPE_BOOL, {.i64 = 0}, 0, 1, DEC },
    { NULL },
};

static const AVClass ring_demuxer_class = {
    .class_name = "podrace_ring demuxer",
    .item_name  = av_default_item_name,
    .option     = ring_options,
    .version    = LIBAVUTIL_VERSION_INT,
};

const FFInputFormat ff_podrace_ring_demuxer = {
    .p.name         = "podrace_ring",
    .p.long_name    = NULL_IF_CONFIG_SMALL("Podrace pictures in shared memory"),
    .p.priv_class   = &ring_demuxer_class,
    .flags_internal = FF_INFMT_FLAG_INIT_CLEANUP,
    .priv_data_size = sizeof(RingContext),
    .read_header    = ring_read_header,
    .read_packet    = ring_read_packet,
    .read_close     = ring_read_close,
};
