// Copyright 2008 Dolphin Emulator Project
// SPDX-License-Identifier: GPL-2.0-or-later

#include "DolphinNoGUI/Platform.h"
#include "DolphinNoGUI/StickReport.h"

#include <OptionParser.h>
#include <atomic>
#include <cerrno>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#ifndef _WIN32
#include <sys/resource.h>
#include <unistd.h>
#else
#include <io.h>
#include <windows.h>
#endif

#include <fmt/format.h>

#include "Common/MsgHandler.h"
#include "Common/ScopeGuard.h"
#include "Common/StringUtil.h"
#include "Core/Boot/Boot.h"
#include "Core/BootManager.h"
#include "Core/Core.h"
#include "Core/DolphinAnalytics.h"
#include "Core/Host.h"
#include "Core/Orca/BootMemory.h"
#include "Core/Orca/BootPhase.h"
#include "Core/Orca/BootThrottle.h"
#include "Core/Orca/Branding.h"
#include "Core/Orca/CrashNote.h"
#include "Core/Orca/Disc.h"
#include "Core/Orca/Games/Lsw1/GameMods.h"
#include "Core/Orca/Profile.h"
#include "Core/Orca/Status.h"
#include "Core/Orca/UX/UX.h"
#include "Core/PowerPC/JitInterface.h"
#include "Core/Rollback/LinkMatch.h"
#include "Core/Rollback/LinkReplay.h"
#include "Core/System.h"
#include "VideoCommon/Present.h"
#include "VideoCommon/VideoEvents.h"

#include "UICommon/CommandLineParse.h"
#ifdef USE_DISCORD_PRESENCE
#include "UICommon/DiscordPresence.h"
#endif
#include "UICommon/UICommon.h"

static std::unique_ptr<Platform> s_platform;
// Arm presentation timing only when the guest game's frame hook is live (not a loader splash).
static std::atomic<bool> s_boot_guest_ready{false};
static std::atomic<std::size_t> s_boot_jit_blocks{0};
static bool s_single_line_panics = false;

static void signal_handler(int)
{
  constexpr char message[] =
      "A signal was received. A second signal will force Podrace to stop.\n";
#ifdef _WIN32
  fputs(message, stderr);
#else
  if (write(STDERR_FILENO, message, sizeof(message)) < 0)
  {
  }
#endif

  s_platform->RequestShutdown();
}

static void PrintPanicLine(const char* text) noexcept
{
  Orca::CrashNote::WriteLine(stdout, text);
}

// At the game's first frame, on the CPU thread: restore pacing.
static void EndBoot()
{
  Orca::BootPhase::Mark(Orca::BootPhase::Phase::GuestHook);
  s_boot_jit_blocks.store(Core::System::GetInstance().GetJitInterface().GetBlockCount(),
                         std::memory_order_relaxed);
  s_boot_guest_ready.store(true, std::memory_order_release);
  Orca::BootThrottle::FinishAtFirstFrame();
}

#ifdef _WIN32
// Like the default handler (a message box), but with Orca branding.
static bool MsgAlertHandler(const char* caption, const char* text, bool yes_no,
                            Common::MsgType style)
{
  if (s_single_line_panics &&
      (style == Common::MsgType::Warning || style == Common::MsgType::Critical))
    return false;  // Already emitted and logged before the handler was called.
  UINT window_style = MB_ICONINFORMATION;
  if (style == Common::MsgType::Question)
    window_style = MB_ICONQUESTION;
  if (style == Common::MsgType::Warning)
    window_style = MB_ICONWARNING;

  return IDYES == MessageBox(nullptr, UTF8ToTStr(Orca::BrandText(text)).c_str(),
                             UTF8ToTStr(caption).c_str(),
                             window_style | (yes_no ? MB_YESNO : MB_OK));
}
#else
// An alert's text on stderr, with Orca branding. Never throws: alerts come from the CPU thread
// inside JIT code (an invalid access), where a C++ exception can't unwind, and fmt::print throws
// when stderr takes fewer bytes than it was given (Orca/CrashNote.h).
static void PrintAlert(const char* text) noexcept
{
  try
  {
    Orca::CrashNote::WriteLine(stderr, Orca::BrandText(text));
  }
  catch (...)
  {
    Orca::CrashNote::WriteLine(stderr, text);
  }
}

// Like the default handler (print to stderr), but with Orca branding.
static bool MsgAlertHandler(const char*, const char* text, bool, Common::MsgType style)
{
  if (s_single_line_panics &&
      (style == Common::MsgType::Warning || style == Common::MsgType::Critical))
    return false;
  PrintAlert(text);
  // Answer no to any question, like the default handler.
  return false;
}
#endif

std::vector<std::string> Host_GetPreferredLocales()
{
  return {};
}

void Host_PPCSymbolsChanged()
{
}

void Host_PPCBreakpointsChanged()
{
}

bool Host_UIBlocksControllerState()
{
  return false;
}

void Host_Message(const HostMessageID id)
{
  if (id == HostMessageID::WMUserStop)
    s_platform->Stop();
}

void Host_UpdateTitle(const std::string& title)
{
  s_platform->ShowTitle(title);
}

void Host_UpdateDisasmDialog()
{
}

void Host_JitCacheInvalidation()
{
}

void Host_JitProfileDataWiped()
{
}

void Host_RequestRenderWindowSize(int width, int height)
{
}

bool Host_RendererHasFocus()
{
  return s_platform->IsWindowFocused();
}

bool Host_RendererHasFullFocus()
{
  // Mouse capturing isn't implemented
  return Host_RendererHasFocus();
}

bool Host_RendererIsFullscreen()
{
  return s_platform->IsWindowFullscreen();
}

bool Host_TASInputHasFocus()
{
  return false;
}

void Host_YieldToUI()
{
}

void Host_TitleChanged()
{
#ifdef USE_DISCORD_PRESENCE
  Discord::UpdateDiscordPresence();
#endif
}

void Host_UpdateDiscordClientID(const std::string& client_id)
{
#ifdef USE_DISCORD_PRESENCE
  Discord::UpdateClientID(client_id);
#endif
}

bool Host_UpdateDiscordPresenceRaw(const std::string& details, const std::string& state,
                                   const std::string& large_image_key,
                                   const std::string& large_image_text,
                                   const std::string& small_image_key,
                                   const std::string& small_image_text,
                                   const int64_t start_timestamp, const int64_t end_timestamp,
                                   const int party_size, const int party_max)
{
#ifdef USE_DISCORD_PRESENCE
  return Discord::UpdateDiscordPresenceRaw(details, state, large_image_key, large_image_text,
                                           small_image_key, small_image_text, start_timestamp,
                                           end_timestamp, party_size, party_max);
#else
  return false;
#endif
}

std::unique_ptr<GBAHostInterface> Host_CreateGBAHost(std::weak_ptr<HW::GBA::Core> core)
{
  return nullptr;
}

static std::unique_ptr<Platform> GetPlatform(const optparse::Values& options)
{
  std::string platform_name = static_cast<const char*>(options.get("platform"));

#if HAVE_X11
  if (platform_name == "x11" || platform_name.empty())
    return Platform::CreateX11Platform();
#endif

#ifdef __linux__
  if (platform_name == "fbdev" || platform_name.empty())
    return Platform::CreateFBDevPlatform();
#endif

#ifdef _WIN32
  if (platform_name == "win32" || platform_name.empty())
    return Platform::CreateWin32Platform();
#endif

  if (platform_name == "headless" || platform_name.empty())
    return Platform::CreateHeadlessPlatform();

  return nullptr;
}

#ifdef _WIN32
#define main app_main
#endif

// Ends the run early when the boot file is missing or unreadable. Reports through the session
// status when a session is active, otherwise on stderr.
static int RefuseBootFile(const Orca::DiscCheck& check)
{
  if (Orca::SessionActive())
    Orca::Status::Error(check.code, check.sentence);
  else
    fmt::print(stderr, "Orca: {} {}\n", check.code, check.sentence);
  Orca::Status::Finish();
  return 1;
}

// ORCA_TEST_COMMANDS: the run ends when stdin says "quit" or closes, so a launcher that dies takes
// its shader preparation with it. Reads the raw file descriptor, not stdin: a thread blocked in a
// FILE read holds that FILE's lock, and fflush(nullptr) at exit would then hang.
static void StopWithStdin()
{
  std::thread([] {
    std::string line;
    char buffer[256];
    bool quit = false;
    while (!quit)
    {
#ifdef _WIN32
      const int got = _read(0, buffer, sizeof(buffer));
#else
      const ssize_t got = read(STDIN_FILENO, buffer, sizeof(buffer));
      if (got < 0 && errno == EINTR)
        continue;
#endif
      if (got <= 0)
        break;
      for (const char c : std::string_view(buffer, static_cast<std::size_t>(got)))
      {
        if (c != '\n')
        {
          line += c;
          continue;
        }
        quit = quit || line == "quit" || line == "quit\r";
        line.clear();
      }
    }
    Orca::Status::Stopping();
    Core::QueueHostJob([](Core::System&) {
      if (s_platform)
        s_platform->Stop();
    });
  }).detach();
}

static int Run(const int argc, char* argv[])
{
  const auto parser =
      CommandLineParse::CreateParser(CommandLineParse::ParserOptions::OmitGUIOptions);
  parser->add_option("-p", "--platform")
      .action("store")
      .help("Window platform to use [%choices]")
      .choices({"headless"
#ifdef __linux__
                ,
                "fbdev"
#endif
#if HAVE_X11
                ,
                "x11"
#endif
#ifdef HAVE_NOGUI_WAYLAND
                ,
                "wayland"
#endif
#ifdef _WIN32
                ,
                "win32"
#endif
      });
  parser->add_option("--sticks").action("store_true").help("Print where the control sticks are");

  optparse::Values& options = CommandLineParse::ParseArguments(parser.get(), argc, argv);
  Orca::BootPhase::Mark(Orca::BootPhase::Phase::Main);
  std::vector<std::string> args = parser->args();

  // Register before reading the boot file, which can raise one.
  Common::RegisterMsgAlertHandler(MsgAlertHandler);
  s_single_line_panics = Orca::SessionActive();
  Common::RegisterPanicAlertLogHandler(s_single_line_panics ? PrintPanicLine : nullptr);

  std::optional<std::string> save_state_path;
  if (options.is_set("save_state"))
  {
    save_state_path = static_cast<const char*>(options.get("save_state"));
  }

  std::string user_directory;
  if (options.is_set("user"))
    user_directory = static_cast<const char*>(options.get("user"));

  if (options.is_set("sticks"))
  {
    UICommon::SetUserDirectory(user_directory);
    UICommon::Init();
    return ReportSticks();
  }

  std::unique_ptr<BootParameters> boot;
  bool game_specified = false;
  if (options.is_set("exec"))
  {
    const std::list<std::string> paths_list = options.all("exec");
    const std::vector<std::string> paths{std::make_move_iterator(std::begin(paths_list)),
                                         std::make_move_iterator(std::end(paths_list))};
    if (const Orca::DiscCheck check = Orca::CheckBootFile(paths.front()); !check.ok)
      return RefuseBootFile(check);
    boot = BootParameters::GenerateFromFile(
        paths, BootSessionData(save_state_path, DeleteSavestateAfterBoot::No));
    game_specified = true;
  }
  else if (options.is_set("nand_title"))
  {
    const std::string hex_string = static_cast<const char*>(options.get("nand_title"));
    if (hex_string.length() != 16)
    {
      fprintf(stderr, "Invalid title ID\n");
      parser->print_help();
      return 1;
    }
    const u64 title_id = std::stoull(hex_string, nullptr, 16);
    boot = std::make_unique<BootParameters>(BootParameters::NANDTitle{title_id});
  }
  else if (args.size())
  {
    if (const Orca::DiscCheck check = Orca::CheckBootFile(args.front()); !check.ok)
      return RefuseBootFile(check);
    boot = BootParameters::GenerateFromFile(
        args.front(), BootSessionData(save_state_path, DeleteSavestateAfterBoot::No));
    args.erase(args.begin());
    game_specified = true;
  }
  else
  {
    parser->print_help();
    return 0;
  }

  // Dolphin couldn't parse the boot file (its alert said why), so don't open a window.
  if (game_specified && !boot)
  {
    fprintf(stderr, "Could not boot the specified file\n");
    Orca::Status::Finish();
    return 1;
  }

#ifdef HAVE_NOGUI_WAYLAND
  const std::string_view platform_name = static_cast<const char*>(options.get("platform"));
  const bool explicit_wayland = platform_name == "wayland";
  if (explicit_wayland ||
      (platform_name.empty() &&
       (std::getenv("WAYLAND_DISPLAY") || std::getenv("WAYLAND_SOCKET"))))
  {
    auto wayland = Platform::CreateWaylandPlatform();
    if (wayland->Init())
      s_platform = std::move(wayland);
    else if (explicit_wayland)
      fputs("Could not open a Wayland window.\n", stderr);
  }
  if (!s_platform && !explicit_wayland)
#endif
  {
    auto platform = GetPlatform(options);
    if (platform && platform->Init())
      s_platform = std::move(platform);
  }
  if (!s_platform)
  {
    fprintf(stderr, "No platform found, or failed to initialize.\n");
    return 1;
  }

  // Input devices use the window's display connection until UICommon shuts them down.
  Common::ScopeGuard platform_guard([] { s_platform.reset(); });
  const WindowSystemInfo wsi = s_platform->GetWindowSystemInfo();

  UICommon::SetUserDirectory(user_directory);
  UICommon::CreateDirectories();
  UICommon::Init();
  if (Orca::SessionActive())
  {
    const auto* disc = boot ? std::get_if<BootParameters::Disc>(&boot->parameters) : nullptr;
    const std::string error = Orca::Lsw1::GameMods::Prepare(disc ? disc->volume.get() : nullptr);
    if (!error.empty())
    {
      Orca::Status::Error("mods", error);
      UICommon::Shutdown();
      return Orca::Status::Finish();
    }
  }

  // Playing a replay ahead for a window that is watched must not slow that window down.
  if (Rollback::LinkReplay::Preparing())
  {
#ifdef _WIN32
    SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
#else
    setpriority(PRIO_PROCESS, 0, 10);
#endif
  }

  // ICE runs while shaders, the apploader and the rest of boot do. The session still starts at
  // the first frame.
  Rollback::LinkMatch::Prestart();
  Orca::BootPhase::LogPending();
  UICommon::InitControllers(wsi);
  if (Orca::SessionActive())
    Orca::UX::Init();

  Common::ScopeGuard ui_common_guard([] {
    Orca::UX::Shutdown();
    UICommon::ShutdownControllers();
    UICommon::Shutdown();
  });

  if (save_state_path && !game_specified)
  {
    fprintf(stderr, "A save state cannot be loaded without specifying a game to launch.\n");
    return 1;
  }

  auto core_state_changed_hook = Core::AddOnStateChangedCallback([](const Core::State state) {
    if (state == Core::State::Uninitialized)
      s_platform->Stop();
  });

#ifdef _WIN32
  std::signal(SIGINT, signal_handler);
  std::signal(SIGTERM, signal_handler);
#else
  // Shut down cleanly on SIGINT and SIGTERM
  struct sigaction sa;
  sa.sa_handler = signal_handler;
  sigemptyset(&sa.sa_mask);
  sa.sa_flags = SA_RESTART | SA_RESETHAND;
  sigaction(SIGINT, &sa, nullptr);
  sigaction(SIGTERM, &sa, nullptr);
#endif

  DolphinAnalytics::Instance().ReportDolphinStart("nogui");

  // Read the existing JIT cache count only on its owning CPU thread, once per VI until the
  // first game presentation. Removing both hooks then leaves no per-frame diagnostic work.
  // This is the resident block count at the latest VI (or guest-hook), not compile attempts.
  Common::EventHook boot_jit_hook = GetVideoEvents().vi_end_field_event.Register([] {
    s_boot_jit_blocks.store(Core::System::GetInstance().GetJitInterface().GetBlockCount(),
                           std::memory_order_relaxed);
  });
  // Remove this diagnostic listener after the first game presentation: no per-frame timer work.
  Common::EventHook boot_phase_frame_hook;
  boot_phase_frame_hook = GetVideoEvents().after_present_event.Register(
      [&boot_phase_frame_hook, &boot_jit_hook, session = Orca::SessionActive(),
       presented = false](PresentInfo& info) mutable {
        const bool waiting_for_guest = session && !s_boot_guest_ready.load(std::memory_order_acquire);
        if (!presented)
        {
          // A loader splash can precede the first game frame. Otherwise FirstFrame is also
          // the first presentation, so there is no separate milestone to report.
          if (waiting_for_guest)
            Orca::BootPhase::Mark(Orca::BootPhase::Phase::FirstPresent);
          presented = true;
        }
        if (waiting_for_guest)
          return;
        boot_jit_hook.reset();
        Orca::BootPhase::FirstFrame(info.frame_count,
                                  s_boot_jit_blocks.load(std::memory_order_relaxed));
        boot_phase_frame_hook.reset();
      });
  if (Orca::GetEnv("ORCA_TEST_COMMANDS") == "1")
    StopWithStdin();

  bool booted = false;
  Orca::BootThrottle::Begin();
  Orca::Status::SetFirstFrameListener(EndBoot);
  Orca::BootMemory::Run([&] {
    booted = BootManager::BootCore(Core::System::GetInstance(), std::move(boot), wsi);
  });
  if (!booted)
  {
    Orca::BootThrottle::Finish(false);
    fprintf(stderr, "Could not boot the specified file\n");
    // In a session, the session status has already reported the error.
    Orca::Status::Finish();
    return 1;
  }

#ifdef USE_DISCORD_PRESENCE
  Discord::UpdateDiscordPresence();
#endif

  s_platform->MainLoop();
  Core::Stop(Core::System::GetInstance());
  Core::Shutdown(Core::System::GetInstance());

  // In a session, the reported error explains a non-zero exit.
  return Orca::Status::Finish();
}

int main(const int argc, char* argv[])
{
  Orca::BootPhase::Start();
  // Windows: a C++ exception names itself on stderr as it is thrown, so a run it ends says why.
  Orca::CrashNote::InstallThrowReporter();
  // And so does a fault (an access violation, a failed assert): its module, offset and the
  // graphics device's state.
  Orca::CrashNote::InstallFaultReporter();
  return Run(argc, argv);
}

#ifdef _WIN32
int wmain(int, wchar_t*[], wchar_t*[])
{
  Orca::BootPhase::Start();
  std::vector<std::string> args = Common::CommandLineToUtf8Argv(GetCommandLineW());
  const int argc = static_cast<int>(args.size());
  std::vector<char*> argv(args.size());
  for (size_t i = 0; i < args.size(); ++i)
    argv[i] = args[i].data();

  return main(argc, argv.data());
}

#undef main
#endif
