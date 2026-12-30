// Copyright 2018 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include "DolphinNoGUI/Platform.h"

#include "Core/Core.h"
#include "Core/HW/ProcessorInterface.h"
#include "Core/HotkeyManager.h"
#include "Core/IOS/IOS.h"
#include "Core/IOS/STM/STM.h"
#include "Core/Orca/Branding.h"
#include "Core/Orca/Profile.h"
#include "Core/System.h"
#include "InputCommon/ControlReference/ControlReference.h"
#include "InputCommon/ControllerInterface/ControllerInterface.h"

Platform::~Platform() = default;

bool Platform::Init()
{
  return true;
}

void Platform::SetTitle(const std::string& title)
{
}

// The Reset hotkey (Hotkeys.ini, General/Reset): the console's reset button. In a session the press
// travels with this player's pad and lands on every machine (Rollback::RequestSyncedReset). Also
// General/Toggle Fullscreen, for a player who bound it in Dolphin. Polled from the window's loop,
// only while the window has focus.
void Platform::PollHotkeys()
{
  if (!g_controller_interface.IsInit())
    return;
  const auto now = std::chrono::steady_clock::now();
  if (now < m_next_hotkey_poll)
    return;
  m_next_hotkey_poll = now + std::chrono::milliseconds(4);
  Core::System& system = Core::System::GetInstance();
  if (Core::GetState(system) != Core::State::Running)
    return;
  g_controller_interface.SetCurrentInputChannel(ciface::InputChannel::Host);
  g_controller_interface.UpdateInput();
  ControlReference::SetInputGate(IsWindowFocused());
  HotkeyManagerEmu::GetStatus(false);
  if (HotkeyManagerEmu::IsPressed(HK_RESET, false))
    system.GetProcessorInterface().ResetButton_Tap();
  if (HotkeyManagerEmu::IsPressed(HK_FULLSCREEN, false))
    RequestFullscreenToggle();
}

void Platform::RequestFullscreenToggle()
{
  const auto now = std::chrono::steady_clock::now();
  if (now - m_last_fullscreen_toggle < std::chrono::milliseconds(250))
    return;
  m_last_fullscreen_toggle = now;
  ToggleFullscreen();
}

void Platform::UpdateRunningFlag()
{
  PollHotkeys();
  UpdateTitle();
  if (m_shutdown_requested.TestAndClear())
  {
    const auto& system = Core::System::GetInstance();
    const auto ios = system.GetIOS();
    const auto stm = ios ? ios->GetDeviceByName("/dev/stm/eventhook") : nullptr;
    // Orca: a session stops at once. The power button would reach only this player's game, which
    // can't answer it while the session waits for the other player.
    if (!Orca::SessionActive() && !m_tried_graceful_shutdown.IsSet() && stm &&
        std::static_pointer_cast<IOS::HLE::STMEventHookDevice>(stm)->HasHookInstalled())
    {
      system.GetProcessorInterface().PowerButton_Tap();
      m_tried_graceful_shutdown.Set();
    }
    else
    {
      m_running.Clear();
    }
  }
}

void Platform::UpdateTitle()
{
  if (Orca::SessionActive() &&
      Core::GetState(Core::System::GetInstance()) != Core::State::Uninitialized)
  {
    const auto now = std::chrono::steady_clock::now();
    if (now >= m_next_title_check)
    {
      m_next_title_check = now + std::chrono::milliseconds(250);
      ShowTitle(Orca::WindowTitle());
    }
  }

  std::optional<std::string> title;
  {
    std::lock_guard lock(m_title_lock);
    title.swap(m_requested_title);
  }
  if (!title || *title == m_shown_title)
    return;
  m_shown_title = std::move(*title);
  SetTitle(m_shown_title);
}

void Platform::ShowTitle(const std::string& title)
{
  std::lock_guard lock(m_title_lock);
  m_requested_title = title;
}

void Platform::Stop()
{
  m_running.Clear();
}

void Platform::RequestShutdown()
{
  m_shutdown_requested.Set();
}
