// Copyright 2023 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include "VideoCommon/FrameDumper.h"

#include "Common/Assert.h"
#include "Common/FileUtil.h"
#include "Common/Image.h"

#include "Core/Config/GraphicsSettings.h"
#include "Core/Config/MainSettings.h"
#include "Core/Rollback/VideoExport.h"

#include "VideoCommon/AbstractFramebuffer.h"
#include "VideoCommon/AbstractGfx.h"
#include "VideoCommon/AbstractPipeline.h"
#include "VideoCommon/AbstractShader.h"
#include "VideoCommon/AbstractStagingTexture.h"
#include "VideoCommon/AbstractTexture.h"
#include "VideoCommon/FramebufferShaderGen.h"
#include "VideoCommon/OnScreenDisplay.h"
#include "VideoCommon/Present.h"
#include "VideoCommon/RenderState.h"
#include "VideoCommon/ShaderCache.h"
#include "VideoCommon/VertexManagerBase.h"

// The video encoder needs the image to be a multiple of x samples.
static constexpr int VIDEO_ENCODER_LCM = 4;

// How many frames of a replay's video the GPU and the dumping thread may be behind the video
// thread.
static constexpr std::size_t MAX_FRAMES_IN_FLIGHT = 3;

static bool DumpFrameToPNG(const FrameData& frame, const std::string& file_name)
{
  return Common::ConvertRGBAToRGBAndSavePNG(file_name, frame.data, frame.width, frame.height,
                                            frame.stride,
                                            Config::Get(Config::GFX_PNG_COMPRESSION_LEVEL));
}

FrameDumper::FrameDumper()
{
  m_frame_end_handle =
      GetVideoEvents().after_frame_event.Register([this](Core::System&) { FlushFrameDump(); });
}

FrameDumper::~FrameDumper()
{
  ShutdownFrameDumping();
}

void FrameDumper::DumpCurrentFrame(const AbstractTexture* src_texture,
                                   const MathUtil::Rectangle<int>& src_rect,
                                   const MathUtil::Rectangle<int>& target_rect, u64 ticks,
                                   int frame_number)
{
  int source_width = src_rect.GetWidth();
  int source_height = src_rect.GetHeight();
  int target_width = target_rect.GetWidth();
  int target_height = target_rect.GetHeight();

  // We only need to render a copy if we need to stretch/scale the XFB copy.
  MathUtil::Rectangle<int> copy_rect = src_rect;
  if (source_width != target_width || source_height != target_height)
  {
    if (!CheckFrameDumpRenderTexture(target_width, target_height))
      return;

    g_gfx->ScaleTexture(m_frame_dump_render_framebuffer.get(),
                        m_frame_dump_render_framebuffer->GetRect(), src_texture, src_rect);
    src_texture = m_frame_dump_render_texture.get();
    copy_rect = src_texture->GetRect();
  }

  m_last_frame = {nullptr, target_width, target_height, 0,
                  m_ffmpeg_dump.FetchState(ticks, frame_number)};
  if (Rollback::VideoExport::Active() && DrawNv12(src_texture, copy_rect))
  {
    m_last_frame.nv12 = true;
    src_texture = m_nv12_texture.get();
    copy_rect = src_texture->GetRect();
  }

  if (!CheckFrameDumpReadbackTexture(copy_rect.GetWidth(), copy_rect.GetHeight()))
    return;

  m_frame_dump_readback_texture->CopyFromTexture(src_texture, copy_rect, 0, 0,
                                                 m_frame_dump_readback_texture->GetRect());
  m_frame_dump_needs_flush = true;
}

bool FrameDumper::DrawNv12(const AbstractTexture* texture, const MathUtil::Rectangle<int>& rect)
{
  // NV12 has a sample of colour for every four pixels.
  if (m_nv12_failed || rect.GetWidth() % 2 != 0 || rect.GetHeight() % 2 != 0)
    return false;

  // Until all of it is there.
  m_nv12_failed = true;
  if (!g_gfx->SupportsUtilityDrawing())
    return false;
  if (!m_nv12_pipeline)
  {
    m_nv12_shader = g_gfx->CreateShaderFromSource(ShaderStage::Pixel,
                                                  FramebufferShaderGen::GenerateNv12PixelShader(),
                                                  nullptr, "NV12 pixel shader");
    if (!m_nv12_shader)
      return false;
    AbstractPipelineConfig config;
    config.vertex_format = nullptr;
    config.vertex_shader = g_shader_cache->GetScreenQuadVertexShader();
    config.geometry_shader = nullptr;
    config.pixel_shader = m_nv12_shader.get();
    config.rasterization_state = RenderState::GetNoCullRasterizationState(PrimitiveType::Triangles);
    config.depth_state = RenderState::GetNoDepthTestingDepthState();
    config.blending_state = RenderState::GetNoBlendingBlendState();
    config.framebuffer_state = RenderState::GetRGBA8FramebufferState();
    config.usage = AbstractPipelineUsage::Utility;
    m_nv12_pipeline = g_gfx->CreatePipeline(config);
    if (!m_nv12_pipeline)
      return false;
  }
  const u32 width = (rect.GetWidth() + 3) / 4;
  const u32 height = rect.GetHeight() / 2 * 3;
  if (!m_nv12_texture || m_nv12_texture->GetWidth() != width ||
      m_nv12_texture->GetHeight() != height)
  {
    m_nv12_framebuffer.reset();
    m_nv12_texture = g_gfx->CreateTexture(
        TextureConfig(width, height, 1, 1, 1, AbstractTextureFormat::RGBA8,
                      AbstractTextureFlag_RenderTarget, AbstractTextureType::Texture_2DArray),
        "NV12 texture");
    if (m_nv12_texture)
      m_nv12_framebuffer = g_gfx->CreateFramebuffer(m_nv12_texture.get(), nullptr);
    if (!m_nv12_framebuffer)
      return false;
  }
  m_nv12_failed = false;

  g_gfx->BeginUtilityDrawing();
  const std::array<s32, 4> uniforms{rect.left, rect.top, rect.GetWidth(), rect.GetHeight()};
  g_vertex_manager->UploadUtilityUniforms(&uniforms, sizeof(uniforms));
  g_gfx->SetAndDiscardFramebuffer(m_nv12_framebuffer.get());
  g_gfx->SetViewportAndScissor(m_nv12_framebuffer->GetRect());
  g_gfx->SetPipeline(m_nv12_pipeline.get());
  g_gfx->SetTexture(0, texture);
  g_gfx->SetSamplerState(0, RenderState::GetPointSamplerState());
  g_gfx->Draw(0, 3);
  g_gfx->EndUtilityDrawing();
  m_nv12_texture->FinishedRendering();
  return true;
}

bool FrameDumper::CheckFrameDumpRenderTexture(u32 target_width, u32 target_height)
{
  // Ensure framebuffer exists (we lazily allocate it in case frame dumping isn't used).
  // Or, resize texture if it isn't large enough to accommodate the current frame.
  if (m_frame_dump_render_texture && m_frame_dump_render_texture->GetWidth() == target_width &&
      m_frame_dump_render_texture->GetHeight() == target_height)
  {
    return true;
  }

  // Recreate texture, but release before creating so we don't temporarily use twice the RAM.
  m_frame_dump_render_framebuffer.reset();
  m_frame_dump_render_texture.reset();
  m_frame_dump_render_texture = g_gfx->CreateTexture(
      TextureConfig(target_width, target_height, 1, 1, 1, AbstractTextureFormat::RGBA8,
                    AbstractTextureFlag_RenderTarget, AbstractTextureType::Texture_2DArray),
      "Frame dump render texture");
  if (!m_frame_dump_render_texture)
  {
    PanicAlertFmt("Failed to allocate frame dump render texture");
    return false;
  }
  m_frame_dump_render_framebuffer =
      g_gfx->CreateFramebuffer(m_frame_dump_render_texture.get(), nullptr);
  ASSERT(m_frame_dump_render_framebuffer);
  return true;
}

bool FrameDumper::CheckFrameDumpReadbackTexture(u32 target_width, u32 target_height)
{
  std::unique_ptr<AbstractStagingTexture>& rbtex = m_frame_dump_readback_texture;
  if (!rbtex && !m_frame_dump_spare_textures.empty())
  {
    rbtex = std::move(m_frame_dump_spare_textures.back());
    m_frame_dump_spare_textures.pop_back();
  }
  if (rbtex && rbtex->GetWidth() == target_width && rbtex->GetHeight() == target_height)
    return true;

  rbtex.reset();
  rbtex = g_gfx->CreateStagingTexture(StagingTextureType::Readback,
                                      TextureConfig(target_width, target_height, 1, 1, 1,
                                                    AbstractTextureFormat::RGBA8, 0,
                                                    AbstractTextureType::Texture_2DArray));
  if (!rbtex)
    return false;

  return true;
}

void FrameDumper::FlushFrameDump()
{
  if (!m_frame_dump_needs_flush)
    return;

  m_frame_dump_in_flight.push_back({std::move(m_frame_dump_readback_texture), m_last_frame});
  m_frame_dump_needs_flush = false;

  if (Rollback::VideoExport::Active())
  {
    // Nothing else submits the frame when there is no window to present it to. The game goes on
    // while the GPU draws it.
    g_gfx->Flush();
    DumpFramesInFlight(MAX_FRAMES_IN_FLIGHT);
  }
  else
  {
    DumpFramesInFlight(0);
  }

  // Shutdown frame dumping if it is no longer active.
  if (!IsFrameDumping())
    ShutdownFrameDumping();
}

void FrameDumper::DumpFramesInFlight(std::size_t most_left)
{
  while (!m_frame_dump_in_flight.empty())
  {
    const bool wait = m_frame_dump_in_flight.size() > most_left;

    // Ensure dumping thread is done with output texture before replacing it.
    if (!FinishFrameData(wait))
      return;

    FrameInFlight& oldest = m_frame_dump_in_flight.front();
    if (!wait && !oldest.texture->TryFlush())
      return;

    if (m_frame_dump_output_texture)
      m_frame_dump_spare_textures.push_back(std::move(m_frame_dump_output_texture));
    m_frame_dump_output_texture = std::move(oldest.texture);
    FrameData frame = oldest.frame;
    m_frame_dump_in_flight.pop_front();

    // Queue encoding of the frame.
    auto& output = m_frame_dump_output_texture;
    output->Flush();
    if (output->Map())
    {
      frame.data = reinterpret_cast<const u8*>(output->GetMappedPointer());
      frame.stride = static_cast<int>(output->GetMappedStride());
      DumpFrameData(frame);
    }
    else
    {
      ERROR_LOG_FMT(VIDEO, "Failed to map texture for dumping.");
    }
  }
}

void FrameDumper::FinishFramesInFlight()
{
  DumpFramesInFlight(0);
  FinishFrameData();
}

void FrameDumper::ShutdownFrameDumping()
{
  // Ensure the last queued readback has been sent to the encoder.
  FlushFrameDump();

  // Ensure previous frames have been encoded.
  FinishFramesInFlight();

  if (!m_frame_dump_thread_running.IsSet())
    return;

  // Wake thread up, and wait for it to exit.
  m_frame_dump_thread_running.Clear();
  m_frame_dump_start.Set();
  if (m_frame_dump_thread.joinable())
    m_frame_dump_thread.join();
  m_frame_dump_render_framebuffer.reset();
  m_frame_dump_render_texture.reset();

  m_frame_dump_readback_texture.reset();
  m_frame_dump_output_texture.reset();
  m_frame_dump_spare_textures.clear();
}

void FrameDumper::DumpFrameData(const FrameData& frame)
{
  m_frame_dump_data = frame;

  if (!m_frame_dump_thread_running.IsSet())
  {
    if (m_frame_dump_thread.joinable())
      m_frame_dump_thread.join();
    m_frame_dump_thread_running.Set();
    m_frame_dump_thread = std::thread(&FrameDumper::FrameDumpThreadFunc, this);
  }

  // Wake worker thread up.
  m_frame_dump_start.Set();
  m_frame_dump_frame_running = true;
}

bool FrameDumper::FinishFrameData(bool wait)
{
  if (!m_frame_dump_frame_running)
    return true;

  if (wait)
    m_frame_dump_done.Wait();
  else if (!m_frame_dump_done.WaitFor(std::chrono::seconds(0)))
    return false;
  m_frame_dump_frame_running = false;

  m_frame_dump_output_texture->Unmap();
  return true;
}

void FrameDumper::FrameDumpThreadFunc()
{
  Common::SetCurrentThreadName("FrameDumping");

  bool dump_to_ffmpeg = !Config::Get(Config::GFX_DUMP_FRAMES_AS_IMAGES);
  bool frame_dump_started = false;

// If Dolphin was compiled without ffmpeg, we only support dumping to images.
#if !defined(HAVE_FFMPEG)
  if (dump_to_ffmpeg)
  {
    WARN_LOG_FMT(VIDEO, "FrameDump: Dolphin was not compiled with FFmpeg, using fallback option. "
                        "Frames will be saved as PNG images instead.");
    dump_to_ffmpeg = false;
  }
#endif

  while (true)
  {
    m_frame_dump_start.Wait();
    if (!m_frame_dump_thread_running.IsSet())
      break;

    auto frame = m_frame_dump_data;

    // Save screenshot
    if (!frame.nv12 && m_screenshot_request.TestAndClear())
    {
      std::lock_guard<std::mutex> lk(m_screenshot_lock);

      if (DumpFrameToPNG(frame, m_screenshot_name))
        OSD::AddMessage("Screenshot saved to " + m_screenshot_name);

      // Reset settings
      m_screenshot_name.clear();
      m_screenshot_completed.Set();
    }

    if (Rollback::VideoExport::Active())
    {
      Rollback::VideoExport::Picture(frame.data, frame.width, frame.height, frame.stride,
                                     frame.nv12, frame.state.ticks);
    }

    if (Config::Get(Config::MAIN_MOVIE_DUMP_FRAMES))
    {
      if (!frame_dump_started)
      {
        if (dump_to_ffmpeg)
          frame_dump_started = StartFrameDumpToFFMPEG(frame);
        else
          frame_dump_started = StartFrameDumpToImage(frame);

        // Stop frame dumping if we fail to start.
        if (!frame_dump_started)
          Config::SetCurrent(Config::MAIN_MOVIE_DUMP_FRAMES, false);
      }

      // If we failed to start frame dumping, don't write a frame.
      if (frame_dump_started)
      {
        if (dump_to_ffmpeg)
          DumpFrameToFFMPEG(frame);
        else
          DumpFrameToImage(frame);
      }
    }

    m_frame_dump_done.Set();
  }

  if (frame_dump_started)
  {
    // No additional cleanup is needed when dumping to images.
    if (dump_to_ffmpeg)
      StopFrameDumpToFFMPEG();
  }
}

#if defined(HAVE_FFMPEG)

bool FrameDumper::StartFrameDumpToFFMPEG(const FrameData& frame)
{
  // If dumping started at boot, the start time must be set to the boot time to maintain audio sync.
  // TODO: Perhaps we should care about this when starting dumping in the middle of emulation too,
  // but it's less important there since the first frame to dump usually gets delivered quickly.
  const u64 start_ticks = frame.state.frame_number == 0 ? 0 : frame.state.ticks;
  return m_ffmpeg_dump.Start(frame.width, frame.height, start_ticks);
}

void FrameDumper::DumpFrameToFFMPEG(const FrameData& frame)
{
  m_ffmpeg_dump.AddFrame(frame);
}

void FrameDumper::StopFrameDumpToFFMPEG()
{
  m_ffmpeg_dump.Stop();
}

#else

bool FrameDumper::StartFrameDumpToFFMPEG(const FrameData&)
{
  return false;
}

void FrameDumper::DumpFrameToFFMPEG(const FrameData&)
{
}

void FrameDumper::StopFrameDumpToFFMPEG()
{
}

#endif  // defined(HAVE_FFMPEG)

std::string FrameDumper::GetFrameDumpNextImageFileName() const
{
  return fmt::format("{}framedump_{}.png", File::GetUserPath(D_DUMPFRAMES_IDX),
                     m_frame_dump_image_counter);
}

bool FrameDumper::StartFrameDumpToImage(const FrameData&)
{
  m_frame_dump_image_counter = 1;
  if (!Config::Get(Config::MAIN_MOVIE_DUMP_FRAMES_SILENT))
  {
    // Only check for the presence of the first image to confirm overwriting.
    // A previous run will always have at least one image, and it's safe to assume that if the user
    // has allowed the first image to be overwritten, this will apply any remaining images as well.
    std::string filename = GetFrameDumpNextImageFileName();
    if (File::Exists(filename))
    {
      if (!AskYesNoFmtT("Frame dump image(s) '{0}' already exists. Overwrite?", filename))
        return false;
    }
  }

  return true;
}

void FrameDumper::DumpFrameToImage(const FrameData& frame)
{
  DumpFrameToPNG(frame, GetFrameDumpNextImageFileName());
  m_frame_dump_image_counter++;
}

void FrameDumper::SaveScreenshot(std::string filename)
{
  std::lock_guard<std::mutex> lk(m_screenshot_lock);
  m_screenshot_name = std::move(filename);
  m_screenshot_request.Set();
}

bool FrameDumper::IsFrameDumping() const
{
  if (m_screenshot_request.IsSet())
    return true;

  if (Config::Get(Config::MAIN_MOVIE_DUMP_FRAMES))
    return true;

  return Rollback::VideoExport::Active();
}

int FrameDumper::GetRequiredResolutionLeastCommonMultiple() const
{
  if (Config::Get(Config::MAIN_MOVIE_DUMP_FRAMES))
    return VIDEO_ENCODER_LCM;
  return 1;
}

void FrameDumper::DoState(PointerWrap& p)
{
#ifdef HAVE_FFMPEG
  m_ffmpeg_dump.DoState(p);
#endif
}
std::unique_ptr<FrameDumper> g_frame_dumper;
