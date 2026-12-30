// Copyright 2019 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include "DolphinNoGUI/Platform.h"

#include "Core/Config/MainSettings.h"
#include "Core/ConfigManager.h"
#include "Core/Core.h"
#include "Core/System.h"

#include <windows.h>
#include <chrono>
#include <climits>
#include <cstdio>
#include <cstdlib>
#include <dwmapi.h>
#include <string>
#include <windowsx.h>

#include "Core/Rollback/LinkReplay.h"
#include "VideoCommon/Present.h"
#include "resource.h"

namespace
{
class PlatformWin32 final : public Platform
{
public:
  ~PlatformWin32() override;

  bool Init() override;
  void SetTitle(const std::string& string) override;
  void MainLoop() override;

  WindowSystemInfo GetWindowSystemInfo() const override;

protected:
  void ToggleFullscreen() override;

private:
  static constexpr TCHAR WINDOW_CLASS_NAME[] = _T("Orca");

  static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wParam, LPARAM lParam);

  static bool RegisterRenderWindowClass();
  bool CreateRenderWindow();
  void UpdateWindowPosition();
  void ProcessEvents();

  HWND m_hwnd{};
  bool m_replay_pointer_hidden = false;

  int m_window_x = Config::Get(Config::MAIN_RENDER_WINDOW_XPOS);
  int m_window_y = Config::Get(Config::MAIN_RENDER_WINDOW_YPOS);
  int m_window_width = Config::Get(Config::MAIN_RENDER_WINDOW_WIDTH);
  int m_window_height = Config::Get(Config::MAIN_RENDER_WINDOW_HEIGHT);
  // The standalone window as it was before full screen, to put back.
  WINDOWPLACEMENT m_windowed_placement{sizeof(WINDOWPLACEMENT)};
  LONG_PTR m_windowed_style = 0;
  LONG_PTR m_windowed_ex_style = 0;
};

PlatformWin32::~PlatformWin32()
{
  if (m_hwnd)
    DestroyWindow(m_hwnd);
}

bool PlatformWin32::RegisterRenderWindowClass()
{
  WNDCLASSEX wc = {};
  wc.cbSize = sizeof(WNDCLASSEX);
  wc.style = 0;
  wc.lpfnWndProc = WndProc;
  wc.cbClsExtra = 0;
  wc.cbWndExtra = 0;
  wc.hInstance = GetModuleHandle(nullptr);
  wc.hIcon = LoadIcon(wc.hInstance, IDI_ICON1);
  wc.hCursor = LoadCursor(nullptr, IDC_ARROW);
  wc.hbrBackground = reinterpret_cast<HBRUSH>(COLOR_WINDOW + 1);
  wc.lpszMenuName = nullptr;
  wc.lpszClassName = WINDOW_CLASS_NAME;
  wc.hIconSm = LoadIcon(wc.hInstance, IDI_ICON1);

  if (!RegisterClassEx(&wc))
  {
    MessageBox(nullptr, _T("Window registration failed."), _T("Error"), MB_ICONERROR | MB_OK);
    return false;
  }

  return true;
}

bool PlatformWin32::CreateRenderWindow()
{
  m_hwnd = CreateWindowEx(WS_EX_CLIENTEDGE, WINDOW_CLASS_NAME, _T("Podrace"),
                          WS_OVERLAPPEDWINDOW, m_window_x < 0 ? CW_USEDEFAULT : m_window_x,
                          m_window_y < 0 ? CW_USEDEFAULT : m_window_y, m_window_width,
                          m_window_height, nullptr, nullptr, GetModuleHandle(nullptr), this);
  if (!m_hwnd)
  {
    MessageBox(nullptr, _T("CreateWindowEx failed."), _T("Error"), MB_ICONERROR | MB_OK);
    return false;
  }

  ShowWindow(m_hwnd, SW_SHOW);
  UpdateWindow(m_hwnd);
  return true;
}

bool PlatformWin32::Init()
{
  if (!RegisterRenderWindowClass() || !CreateRenderWindow())
    return false;

  if (Config::Get(Config::MAIN_FULLSCREEN))
  {
    ToggleFullscreen();
    ProcessEvents();
  }

  if (Config::Get(Config::MAIN_DISABLE_SCREENSAVER))
    SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);

  UpdateWindowPosition();
  return true;
}

void PlatformWin32::SetTitle(const std::string& string)
{
  SetWindowTextW(m_hwnd, UTF8ToWString(string).c_str());
}

void PlatformWin32::MainLoop()
{
  while (IsRunning())
  {
    UpdateRunningFlag();
    Core::HostDispatchJobs(Core::System::GetInstance());
    ProcessEvents();
    UpdateWindowPosition();
    if (const bool hide = Rollback::LinkReplay::HidesPointer(); hide != m_replay_pointer_hidden)
    {
      m_replay_pointer_hidden = hide;
      // Windows only asks for the pointer again once it moves.
      POINT at{};
      if (GetCursorPos(&at) && WindowFromPoint(at) == m_hwnd)
        SetCursorPos(at.x, at.y);
    }

    // TODO: Is this sleep appropriate?
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
  }
}

// Borderless full screen on the monitor the window is on: no frame, covering the whole monitor.
// The swap chain follows through WM_SIZE, and a backend set to exclusive full screen sees it through
// Host_RendererIsFullscreen.
void PlatformWin32::ToggleFullscreen()
{
  if (!m_hwnd)
    return;
  if (!m_window_fullscreen)
  {
    MONITORINFO monitor{sizeof(MONITORINFO)};
    if (!GetWindowPlacement(m_hwnd, &m_windowed_placement) ||
        !GetMonitorInfo(MonitorFromWindow(m_hwnd, MONITOR_DEFAULTTONEAREST), &monitor))
    {
      return;
    }
    UpdateWindowPosition();
    m_windowed_style = GetWindowLongPtr(m_hwnd, GWL_STYLE);
    m_windowed_ex_style = GetWindowLongPtr(m_hwnd, GWL_EXSTYLE);
    m_window_fullscreen = true;
    SetWindowLongPtr(m_hwnd, GWL_STYLE,
                     (m_windowed_style & ~static_cast<LONG_PTR>(WS_OVERLAPPEDWINDOW)) | WS_POPUP);
    SetWindowLongPtr(m_hwnd, GWL_EXSTYLE,
                     m_windowed_ex_style & ~static_cast<LONG_PTR>(WS_EX_CLIENTEDGE |
                                                                 WS_EX_WINDOWEDGE));
    const RECT& r = monitor.rcMonitor;
    SetWindowPos(m_hwnd, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top,
                 SWP_FRAMECHANGED | SWP_NOOWNERZORDER | SWP_SHOWWINDOW);
  }
  else
  {
    m_window_fullscreen = false;
    SetWindowLongPtr(m_hwnd, GWL_STYLE, m_windowed_style);
    SetWindowLongPtr(m_hwnd, GWL_EXSTYLE, m_windowed_ex_style);
    SetWindowPlacement(m_hwnd, &m_windowed_placement);
    SetWindowPos(m_hwnd, nullptr, 0, 0, 0, 0,
                 SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER);
    UpdateWindowPosition();
  }
}

WindowSystemInfo PlatformWin32::GetWindowSystemInfo() const
{
  WindowSystemInfo wsi;
  wsi.type = WindowSystemType::Windows;
  wsi.render_window = reinterpret_cast<void*>(m_hwnd);
  wsi.render_surface = reinterpret_cast<void*>(m_hwnd);
  return wsi;
}

void PlatformWin32::UpdateWindowPosition()
{
  if (m_window_fullscreen)
    return;

  RECT rc = {};
  if (!GetWindowRect(m_hwnd, &rc))
    return;

  m_window_x = rc.left;
  m_window_y = rc.top;
  m_window_width = rc.right - rc.left;
  m_window_height = rc.bottom - rc.top;
}

void PlatformWin32::ProcessEvents()
{
  MSG msg;
  while (PeekMessage(&msg, m_hwnd, 0, 0, PM_REMOVE))
  {
    TranslateMessage(&msg);
    DispatchMessage(&msg);
  }
  // Out of sight, the presenter skips what only a visible window needs.
  RECT client{};
  const bool visible = IsWindowVisible(m_hwnd) && !IsIconic(m_hwnd) &&
                       GetClientRect(m_hwnd, &client) && client.right > client.left &&
                       client.bottom > client.top;
  VideoCommon::Presenter::SetSurfaceVisible(visible);
}

LRESULT PlatformWin32::WndProc(const HWND hwnd, const UINT msg, const WPARAM wParam,
                               const LPARAM lParam)
{
  PlatformWin32* platform = reinterpret_cast<PlatformWin32*>(GetWindowLongPtr(hwnd, GWLP_USERDATA));
  switch (msg)
  {
  case WM_NCCREATE:
  {
    platform = static_cast<PlatformWin32*>(reinterpret_cast<CREATESTRUCT*>(lParam)->lpCreateParams);
    SetWindowLongPtr(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(platform));
    return DefWindowProc(hwnd, msg, wParam, lParam);
  }

  case WM_CREATE:
  {
    if (hwnd)
    {
      // Remove rounded corners from the render window on Windows 11
      constexpr DWM_WINDOW_CORNER_PREFERENCE corner_preference = DWMWCP_DONOTROUND;
      DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner_preference,
                            sizeof(corner_preference));
    }
  }
  break;

  case WM_SIZE:
  {
    if (g_presenter)
      g_presenter->ResizeSurface(LOWORD(lParam), HIWORD(lParam));
  }
  break;

  case WM_KEYDOWN:
    if (Rollback::LinkReplay::Enabled())
    {
      const bool repeat = (lParam & (1 << 30)) != 0;
      if (wParam == 'F' && !repeat)
      {
        platform->RequestFullscreenToggle();
        return 0;
      }
      using RK = Rollback::LinkReplay::ReplayKey;
      std::optional<RK> rk;
      switch (wParam)
      {
      case VK_SPACE: rk = RK::Space; break;
      case 'K': rk = RK::K; break;
      case 'J': rk = RK::J; break;
      case 'L': rk = RK::L; break;
      case VK_LEFT: rk = RK::Left; break;
      case VK_RIGHT: rk = RK::Right; break;
      case VK_OEM_COMMA: rk = RK::Comma; break;
      case VK_OEM_PERIOD: rk = RK::Period; break;
      case VK_OEM_MINUS: case VK_OEM_4: rk = RK::Minus; break;
      case VK_OEM_PLUS: case VK_OEM_6: rk = RK::Plus; break;
      case '0': rk = RK::Zero; break;
      case 'N': rk = RK::N; break;
      case 'P': rk = RK::P; break;
      case VK_PRIOR: rk = RK::PageUp; break;
      case VK_NEXT: rk = RK::PageDown; break;
      case VK_HOME: rk = RK::Home; break;
      case VK_END: rk = RK::End; break;
      case 'H': rk = RK::H; break;
      case 'Q': rk = RK::Q; break;
      case VK_ESCAPE: rk = RK::Escape; break;
      default: break;
      }
      if (rk && Rollback::LinkReplay::KeyEvent(*rk, repeat))
        return 0;
      if (wParam == VK_F11 && !repeat)
        platform->RequestFullscreenToggle();
    }
    else if (wParam == VK_ESCAPE)
    {
      platform->RequestShutdown();
    }
    else if (wParam == VK_F11 && !(lParam & (1 << 30)))
    {
      platform->RequestFullscreenToggle();
    }
    break;

  case WM_SETFOCUS:
    if (platform)
      platform->m_window_focus = true;
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_KILLFOCUS:
    if (platform)
      platform->m_window_focus = false;
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_SYSKEYDOWN:
  case WM_SYSCHAR:
    // Alt+Enter: full screen on or off, as in Dolphin. Bit 29 is Alt held; bit 30 an auto-repeat.
    // The WM_SYSCHAR that follows is swallowed too, or Windows beeps.
    if (platform && wParam == VK_RETURN && (lParam & (1 << 29)))
    {
      if (msg == WM_SYSKEYDOWN && !(lParam & (1 << 30)))
        platform->RequestFullscreenToggle();
      return 0;
    }
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_MOUSEMOVE:
    if (Rollback::LinkReplay::Enabled())
    {
      RECT area{};
      if (GetClientRect(hwnd, &area) && area.right > 0 && area.bottom > 0)
        Rollback::LinkReplay::PointerMove(static_cast<float>(GET_X_LPARAM(lParam)) / area.right,
                                          static_cast<float>(GET_Y_LPARAM(lParam)) / area.bottom);
      TRACKMOUSEEVENT track{sizeof(track), TME_LEAVE, hwnd, 0};
      TrackMouseEvent(&track);
    }
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_MOUSELEAVE:
    Rollback::LinkReplay::PointerLeave();
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_SETCURSOR:
    if (LOWORD(lParam) == HTCLIENT && Rollback::LinkReplay::HidesPointer())
    {
      SetCursor(nullptr);
      return TRUE;
    }
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_LBUTTONUP:
    if (Rollback::LinkReplay::Enabled())
    {
      if (GetCapture() == hwnd)
        ReleaseCapture();
      RECT area{};
      if (GetClientRect(hwnd, &area) && area.right > 0 && area.bottom > 0)
        Rollback::LinkReplay::PointerButton(static_cast<float>(GET_X_LPARAM(lParam)) / area.right,
                                            static_cast<float>(GET_Y_LPARAM(lParam)) / area.bottom,
                                            false);
    }
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_LBUTTONDOWN:
    if (Rollback::LinkReplay::Enabled())
    {
      RECT area{};
      if (GetClientRect(hwnd, &area) && area.right > 0 && area.bottom > 0 &&
          Rollback::LinkReplay::PointerButton(
              static_cast<float>(GET_X_LPARAM(lParam)) / area.right,
              static_cast<float>(GET_Y_LPARAM(lParam)) / area.bottom, true))
      {
        SetCapture(hwnd);
        return 0;
      }
    }
    return DefWindowProc(hwnd, msg, wParam, lParam);

  case WM_CLOSE:
    platform->RequestShutdown();
    break;

  default:
    return DefWindowProc(hwnd, msg, wParam, lParam);
  }

  return 0;
}
}  // namespace

std::unique_ptr<Platform> Platform::CreateWin32Platform()
{
  return std::make_unique<PlatformWin32>();
}
