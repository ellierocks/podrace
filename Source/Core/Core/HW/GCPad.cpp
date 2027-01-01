// Copyright 2010 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/HW/GCPad.h"

#include <string>

#include "Common/Common.h"
#include "Core/HW/GCPadEmu.h"
#include "Core/Orca/Profile.h"
#include "InputCommon/ControllerEmu/ControlGroup/ControlGroup.h"
#include "InputCommon/ControllerEmu/StickGate.h"
#include "InputCommon/ControllerInterface/ControllerInterface.h"
#include "InputCommon/GCPadStatus.h"
#include "InputCommon/InputConfig.h"
#include "InputCommon/StickShape.h"

namespace Pad
{
static InputConfig s_config("GCPadNew", _trans("Pad"), "GCPad", "Pad");
static Common::EventHook s_gamepads_hook;

// A port's calibration and dead zone aren't for another type of gamepad in the same place.
static void FollowGamepads()
{
  // A name can have any letter in it, which std::getenv loses on Windows.
  const std::string gamepads = Orca::GetEnv("PODRACE_GC_GAMEPADS");
  if (gamepads.empty())
    return;
  const auto devices = g_controller_interface.GetAllDeviceStrings();
  for (int port = 0; port < s_config.GetControllerCount(); ++port)
  {
    static_cast<ControllerEmu::ReshapableInput*>(GetGroup(port, PadGroup::MainStick))
        ->SetTuningUsed(!InputCommon::IsAnotherGamepad(gamepads, port, devices));
  }
}

InputConfig* GetConfig()
{
  return &s_config;
}

void Shutdown()
{
  s_gamepads_hook = {};
  s_config.UnregisterHotplugCallback();

  s_config.ClearControllers();
}

void Initialize()
{
  if (s_config.ControllersNeedToBeCreated())
  {
    for (unsigned int i = 0; i < 4; ++i)
      s_config.CreateController<GCPad>(i);
  }

  s_config.RegisterHotplugCallback();

  // Load the saved controller config
  s_config.LoadConfig();

  s_gamepads_hook = g_controller_interface.RegisterDevicesChangedCallback(FollowGamepads);
  FollowGamepads();
}

void LoadConfig()
{
  s_config.LoadConfig();
}

void GenerateDynamicInputTextures()
{
  s_config.GenerateControllerTextures();
}

bool IsInitialized()
{
  return !s_config.ControllersNeedToBeCreated();
}

GCPadStatus GetStatus(int pad_num)
{
  return static_cast<GCPad*>(s_config.GetController(pad_num))->GetInput();
}

ControllerEmu::ControlGroup* GetGroup(int pad_num, PadGroup group)
{
  return static_cast<GCPad*>(s_config.GetController(pad_num))->GetGroup(group);
}

void Rumble(const int pad_num, const ControlState strength)
{
  static_cast<GCPad*>(s_config.GetController(pad_num))->SetOutput(strength);
}

void ResetRumble(const int pad_num)
{
  static_cast<GCPad*>(s_config.GetController(pad_num))->SetOutput(0.0);
}

bool GetMicButton(const int pad_num)
{
  return static_cast<GCPad*>(s_config.GetController(pad_num))->GetMicButton();
}
}  // namespace Pad
