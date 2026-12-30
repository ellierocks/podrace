// Copyright 2018 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#pragma once

#include <atomic>
#include <chrono>
#include <memory>
#include <mutex>
#include <optional>
#include <string>

#include "Common/Flag.h"
#include "Common/WindowSystemInfo.h"

class Platform
{
public:
  virtual ~Platform();

  bool IsRunning() const { return m_running.IsSet(); }
  bool IsWindowFocused() const { return m_window_focus; }
  bool IsWindowFullscreen() const { return m_window_fullscreen; }

  virtual bool Init();
  virtual void SetTitle(const std::string& title);
  virtual void MainLoop() = 0;

  virtual WindowSystemInfo GetWindowSystemInfo() const = 0;

  // Requests a window title from any thread; the main loop applies it.
  void ShowTitle(const std::string& title);

  // Requests a graceful shutdown, from SIGINT/SIGTERM.
  void RequestShutdown();

  // Request an immediate shutdown.
  void Stop();

  static std::unique_ptr<Platform> CreateHeadlessPlatform();
#ifdef HAVE_NOGUI_WAYLAND
  static std::unique_ptr<Platform> CreateWaylandPlatform();
#endif
#ifdef HAVE_X11
  static std::unique_ptr<Platform> CreateX11Platform();
#endif

#ifdef __linux__
  static std::unique_ptr<Platform> CreateFBDevPlatform();
#endif

#ifdef _WIN32
  static std::unique_ptr<Platform> CreateWin32Platform();
#endif

protected:
  void UpdateRunningFlag();
  void PollHotkeys();
  // Full screen on or off, from the window's own keys or Dolphin's Toggle Fullscreen hotkey. A
  // second request within 250 ms is the same press arriving both ways, so it is dropped.
  void RequestFullscreenToggle();
  // Per-platform: switches the window between windowed and full screen.
  virtual void ToggleFullscreen() {}
  // Applies the newest requested title on the main loop's thread. In a session it also refreshes
  // the title (at most every 250 ms) to follow the link's status.
  void UpdateTitle();

  Common::Flag m_running{true};
  Common::Flag m_shutdown_requested{false};
  Common::Flag m_tried_graceful_shutdown{false};

  // Atomic: the CPU thread reads it through Host_RendererHasFocus.
  std::atomic<bool> m_window_focus = true;
  bool m_window_fullscreen = false;

private:
  // Titles are set only on the main loop's thread. On Win32, setting one from the emulation thread
  // blocks on the main thread, which could deadlock with this lock.
  std::mutex m_title_lock;
  std::optional<std::string> m_requested_title;
  std::string m_shown_title;
  std::chrono::steady_clock::time_point m_next_title_check{};
  std::chrono::steady_clock::time_point m_next_hotkey_poll{};
  std::chrono::steady_clock::time_point m_last_fullscreen_toggle{};
};
