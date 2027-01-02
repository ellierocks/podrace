// Copyright 2023 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <cstddef>
#include <deque>
#include <memory>
#include <vector>

#include "Common/CommonTypes.h"
#include "Common/Event.h"
#include "Common/Flag.h"
#include "Common/MathUtil.h"
#include "Common/Thread.h"

#include "VideoCommon/FrameDumpFFMpeg.h"
#include "VideoCommon/VideoEvents.h"

class AbstractStagingTexture;
class AbstractTexture;
class AbstractFramebuffer;
class AbstractPipeline;
class AbstractShader;

class FrameDumper
{
public:
  FrameDumper();
  ~FrameDumper();

  // Ensures all rendered frames are queued for encoding.
  void FlushFrameDump();

  // Waits until every frame that was queued for encoding has been encoded. On the video thread.
  void FinishFramesInFlight();

  // Fills the frame dump staging texture with the current XFB texture.
  void DumpCurrentFrame(const AbstractTexture* src_texture,
                        const MathUtil::Rectangle<int>& src_rect,
                        const MathUtil::Rectangle<int>& target_rect, u64 ticks, int frame_number);

  void SaveScreenshot(std::string filename);

  bool IsFrameDumping() const;
  int GetRequiredResolutionLeastCommonMultiple() const;

  void DoState(PointerWrap& p);

private:
  // NOTE: The methods below are called on the framedumping thread.
  void FrameDumpThreadFunc();
  bool StartFrameDumpToFFMPEG(const FrameData&);
  void DumpFrameToFFMPEG(const FrameData&);
  void StopFrameDumpToFFMPEG();
  std::string GetFrameDumpNextImageFileName() const;
  bool StartFrameDumpToImage(const FrameData&);
  void DumpFrameToImage(const FrameData&);

  void ShutdownFrameDumping();

  // Checks that the frame dump render texture exists and is the correct size.
  bool CheckFrameDumpRenderTexture(u32 target_width, u32 target_height);

  // Checks that the frame dump readback texture exists and is the correct size.
  bool CheckFrameDumpReadbackTexture(u32 target_width, u32 target_height);

  // Draws this part of a texture into m_nv12_texture, as a video's encoder takes it. Returns false
  // if the GPU can't, and the dumping thread has to do it.
  bool DrawNv12(const AbstractTexture* texture, const MathUtil::Rectangle<int>& rect);

  // Asynchronously encodes the specified frame to the frame dump.
  void DumpFrameData(const FrameData& frame);

  // Gives the queued frames to the dumping thread, oldest first. Waits for the GPU and that thread
  // only while more than this many are left, and otherwise stops at the first that isn't ready.
  void DumpFramesInFlight(std::size_t most_left);

  // Ensures the frame the dumping thread has is encoded. Without `wait`, returns false if it isn't.
  bool FinishFrameData(bool wait = true);

  std::thread m_frame_dump_thread;
  Common::Flag m_frame_dump_thread_running;

  // Used to kick frame dump thread.
  Common::Event m_frame_dump_start;

  // Set by frame dump thread on frame completion.
  Common::Event m_frame_dump_done;

  // The last frame, without its data: with the emulation state during the swap.
  FrameData m_last_frame;

  // Communication of frame between video and dump threads.
  FrameData m_frame_dump_data;

  // Texture used for screenshot/frame dumping
  std::unique_ptr<AbstractTexture> m_frame_dump_render_texture;
  std::unique_ptr<AbstractFramebuffer> m_frame_dump_render_framebuffer;

  // Made for a replay's video, and kept until the emulator closes.
  std::unique_ptr<AbstractShader> m_nv12_shader;
  std::unique_ptr<AbstractPipeline> m_nv12_pipeline;
  std::unique_ptr<AbstractTexture> m_nv12_texture;
  std::unique_ptr<AbstractFramebuffer> m_nv12_framebuffer;
  bool m_nv12_failed = false;

  // The last frame is copied into the readback texture, waits in flight for the GPU to do that, and
  // is the output texture while the dumping thread reads it. Then its texture is spare.
  struct FrameInFlight
  {
    std::unique_ptr<AbstractStagingTexture> texture;
    // Its data and stride are known once the texture is mapped.
    FrameData frame;
  };
  std::unique_ptr<AbstractStagingTexture> m_frame_dump_readback_texture;
  std::deque<FrameInFlight> m_frame_dump_in_flight;
  std::unique_ptr<AbstractStagingTexture> m_frame_dump_output_texture;
  std::vector<std::unique_ptr<AbstractStagingTexture>> m_frame_dump_spare_textures;
  // Set when readback texture holds a frame that needs to be dumped.
  bool m_frame_dump_needs_flush = false;
  // Set when thread is processing output texture.
  bool m_frame_dump_frame_running = false;

  // Used to generate screenshot names.
  u32 m_frame_dump_image_counter = 0;

  FFMpegFrameDump m_ffmpeg_dump;

  // Screenshots
  Common::Flag m_screenshot_request;
  Common::Event m_screenshot_completed;
  std::mutex m_screenshot_lock;
  std::string m_screenshot_name;

  Common::EventHook m_frame_end_handle;
};

extern std::unique_ptr<FrameDumper> g_frame_dumper;
