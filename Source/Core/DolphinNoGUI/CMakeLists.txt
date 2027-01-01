add_executable(dolphin-nogui
  Platform.cpp
  Platform.h
  PlatformHeadless.cpp
  MainNoGUI.cpp
  StickReport.cpp
  StickReport.h
)

# The synchronous boot call owns scope guards that must unwind on allocation failure.
if(NOT MSVC)
  set_property(SOURCE MainNoGUI.cpp APPEND PROPERTY COMPILE_OPTIONS -fexceptions)
endif()

if(X11_FOUND)
  target_sources(dolphin-nogui PRIVATE PlatformX11.cpp)
  target_link_libraries(dolphin-nogui PRIVATE PkgConfig::XRANDR PkgConfig::X11)
endif()

if(TARGET wayland_protocols AND XKBCOMMON_FOUND)
  target_sources(dolphin-nogui PRIVATE PlatformWayland.cpp)
  target_compile_definitions(dolphin-nogui PRIVATE HAVE_NOGUI_WAYLAND=1)
  target_link_libraries(dolphin-nogui PRIVATE wayland_protocols)
endif()

if(WIN32)
  target_sources(dolphin-nogui PRIVATE PlatformWin32.cpp)
endif()

if(${CMAKE_SYSTEM_NAME} STREQUAL "Linux")
  target_sources(dolphin-nogui PRIVATE PlatformFBDev.cpp)
endif()

if (WIN32)
  target_sources(dolphin-nogui PRIVATE DolphinNoGUI.exe.manifest DolphinNoGUI.rc)
  # The program's version resource (DolphinNoGUI.rc), what Windows and antivirus show: ORCA_VERSION
  # as a string and as the four numbers VERSIONINFO wants. The release workflow sets it.
  set(ORCA_VERSION "0.0.0" CACHE STRING "Podrace's version, for the Windows version resource")
  string(REGEX MATCHALL "[0-9]+" ORCA_VERSION_PARTS "${ORCA_VERSION}")
  list(APPEND ORCA_VERSION_PARTS 0 0 0 0)
  list(SUBLIST ORCA_VERSION_PARTS 0 4 ORCA_VERSION_PARTS)
  list(JOIN ORCA_VERSION_PARTS "," ORCA_VERSION_NUM)
  configure_file(orca-version.h.in "${CMAKE_CURRENT_BINARY_DIR}/orca-version.h" @ONLY)
  target_include_directories(dolphin-nogui PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")

  set_target_properties(dolphin-nogui PROPERTIES
    DEBUG_POSTFIX    D
    OUTPUT_NAME      DolphinNoGUI
  )
else()
  set_target_properties(dolphin-nogui PROPERTIES OUTPUT_NAME dolphin-emu-nogui)
endif()

target_link_libraries(dolphin-nogui
PRIVATE
  core
  uicommon
  cpp-optparse
)

if(WIN32)
  # needed for adjusting window decorations with DwmSetWindowAttribute
  target_link_libraries(dolphin-nogui PRIVATE dwmapi.lib)
endif()

if(MSVC)
  # Add precompiled header
  target_link_libraries(dolphin-nogui PRIVATE use_pch)
endif()

if(USE_DISCORD_PRESENCE)
  target_compile_definitions(dolphin-nogui PRIVATE -DUSE_DISCORD_PRESENCE)
endif()

if(NOT ENABLE_QT)
  # On Windows and Linux, Sys must sit next to the executable, and normally DolphinQt's build puts
  # it there. Without Qt, link or copy it here. With Qt on, leave it to DolphinQt to avoid a race.
  add_custom_command(TARGET dolphin-nogui POST_BUILD
    COMMAND ${CMAKE_COMMAND}
      -Dtarget="${CMAKE_SOURCE_DIR}/Data/Sys"
      -Dlink="${CMAKE_RUNTIME_OUTPUT_DIRECTORY}/Sys"
      -P="${CMAKE_SOURCE_DIR}/CMake/DolphinSymlinkOrCopy.cmake"
  )
endif()

set(CPACK_PACKAGE_EXECUTABLES ${CPACK_PACKAGE_EXECUTABLES} dolphin-nogui)
if (NOT WIN32)
  install(TARGETS dolphin-nogui RUNTIME DESTINATION ${CMAKE_INSTALL_BINDIR})
endif()
