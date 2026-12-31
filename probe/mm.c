// Replays what the game does for a sample it can't find: the previous WAV still in the buffer, length -1.
#include <windows.h>
#include <mmsystem.h>
#include <stdio.h>
static BYTE buffer[0x100000];
static void run(LONG length) {
    MMIOINFO info = {0};
    info.fccIOProc = FOURCC_MEM; info.cchBuffer = length; info.pchBuffer = (HPSTR)buffer;
    HMMIO m = mmioOpenA(NULL, &info, MMIO_ALLOCBUF);
    printf("length=%ld open=%p err=%u", length, (void *)m, info.wErrorRet);
    if (m) {
        MMCKINFO riff = {0}, fmt = {0}, data = {0}; WAVEFORMATEX w = {0};
        int a = mmioDescend(m, &riff, NULL, 0);
        fmt.ckid = mmioFOURCC('f','m','t',' ');
        int b = mmioDescend(m, &fmt, &riff, MMIO_FINDCHUNK);
        LONG c = mmioRead(m, (HPSTR)&w, 16);
        int d = mmioAscend(m, &fmt, 0);
        LONG s = mmioSeek(m, riff.dwDataOffset + 4, SEEK_SET);
        data.ckid = mmioFOURCC('d','a','t','a');
        int e = mmioDescend(m, &data, &riff, MMIO_FINDCHUNK);
        printf(" riff=%d fmt=%d read=%ld ascend=%d seek=%ld data=%d size=%lu", a, b, c, d, s, e, data.cksize);
        mmioClose(m, 0);
    }
    puts(""); fflush(stdout);
}
int main(void) {
    DWORD n = 4000, at = 0; WAVEFORMATEX w = {1, 1, 22050, 44100, 2, 16, 0};
#define PUT(p, s) memcpy(buffer + at, p, s), at += s
    DWORD whole = n + 36, sixteen = 16;
    PUT("RIFF", 4); PUT(&whole, 4); PUT("WAVEfmt ", 8); PUT(&sixteen, 4); PUT(&w, 16); PUT("data", 4); PUT(&n, 4);
    run(at + n); run(-1);
    return 0;
}
