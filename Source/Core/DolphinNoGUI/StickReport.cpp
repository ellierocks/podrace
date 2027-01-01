// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "DolphinNoGUI/StickReport.h"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>
#include <thread>

#ifdef _WIN32
#include <io.h>
#else
#include <unistd.h>
#endif

#include "Common/Config/Config.h"
#include "Common/WindowSystemInfo.h"
#include "Core/Config/MainSettings.h"
#include "Core/HW/GCPad.h"
#include "Core/HW/GCPadEmu.h"
#include "Core/HW/SI/SI_Device.h"
#include "InputCommon/ControllerEmu/ControlGroup/AnalogStick.h"
#include "InputCommon/ControllerEmu/ControllerEmu.h"
#include "InputCommon/ControllerInterface/ControllerInterface.h"
#include "InputCommon/GCAdapter.h"
#include "InputCommon/GCPadStatus.h"

namespace
{
using Place = std::array<int, 2>;

int Whole(double v)
{
  return static_cast<int>(std::lround(std::clamp(v, -1.0, 1.0) * 32767));
}

std::string Gamepads()
{
  std::string line = "gamepads";
  for (const std::string& name : g_controller_interface.GetAllDeviceStrings())
  {
    if (name.starts_with("SDL/"))
      line += '\t' + name;
  }
  return line;
}
}  // namespace

int ReportSticks()
{
  // The launcher holds the other end, so this can't outlive it, even if it crashes.
  std::thread([] {
    char byte;
#ifdef _WIN32
    (void)_read(0, &byte, 1);
#else
    (void)!read(STDIN_FILENO, &byte, 1);
#endif
    std::_Exit(0);
  }).detach();

  // Only then is the adapter opened, whatever plays port 2 otherwise. A game doesn't play on it either
  // when port 1 is set to something else (Rollback::UsesLocalGameCubeAdapter).
  const bool uses_adapter = Config::GetBase(Config::GetInfoForSIDevice(0)) ==
                            SerialInterface::SIDEVICE_WIIU_ADAPTER;
  for (int port = 0; uses_adapter && port < 2; ++port)
  {
    Config::SetCurrent(Config::GetInfoForSIDevice(port),
                       SerialInterface::SIDEVICE_WIIU_ADAPTER);
  }
  g_controller_interface.Initialize(WindowSystemInfo{});
  GCAdapter::Init();
  Pad::Initialize();

  std::string gamepads = "gamepads";
  std::array<std::optional<Place>, 2> mapped, adapter;
  for (int tick = 0;; ++tick)
  {
    // Only what a gamepad says counts. On Windows the keyboard is read without a window too, and comes
    // back with every change of devices.
    for (const std::string& name : g_controller_interface.GetAllDeviceStrings())
    {
      if (!name.ends_with("/Keyboard Mouse"))
        continue;
      g_controller_interface.RemoveDevice(
          [](const auto* device) { return device->GetName() == "Keyboard Mouse"; });
      break;
    }
    if (std::string now = Gamepads(); now != gamepads)
    {
      gamepads = std::move(now);
      std::puts(gamepads.c_str());
    }
    g_controller_interface.SetCurrentInputChannel(ciface::InputChannel::SerialInterface);
    g_controller_interface.UpdateInput();
    for (int port = 0; port < 2; ++port)
    {
      const auto* stick =
          static_cast<ControllerEmu::AnalogStick*>(Pad::GetGroup(port, PadGroup::MainStick));
      Place place;
      {
        const auto lock = ControllerEmu::EmulatedController::GetStateLock();
        const auto state = stick->GetReshapableState(false);
        place = {Whole(state.x), Whole(state.y)};
      }
      if (mapped[port] != place)
      {
        mapped[port] = place;
        std::printf("port %d %d %d\n", port + 1, place[0], place[1]);
      }
      if (uses_adapter && GCAdapter::IsDetected(nullptr) && GCAdapter::DeviceConnected(port))
      {
        const GCPadStatus pad = GCAdapter::Input(port);
        place = {(pad.stickX - 128) * 256, (pad.stickY - 128) * 256};
        if (adapter[port] != place)
        {
          adapter[port] = place;
          std::printf("adapter %d %d %d\n", port + 1, place[0], place[1]);
        }
      }
      else if (adapter[port])
      {
        adapter[port].reset();
        std::printf("gone %d\n", port + 1);
      }
    }
    // The adapter's thread takes a moment to open it.
    if (tick == 60)
      std::puts("ready");
    if (std::fflush(stdout))
      std::_Exit(0);
    std::this_thread::sleep_for(std::chrono::milliseconds(8));
  }
}
