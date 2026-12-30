// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Rollback/ShowInput.h"

#include <array>
#include <cstdlib>
#include <optional>
#include <string>

#include <SFML/Network/IpAddress.hpp>
#include <SFML/Network/UdpSocket.hpp>

#include "Common/CommonTypes.h"
#include "Common/StringUtil.h"
#include "Core/Rollback/Rollback.h"
#include "InputCommon/GCPadStatus.h"

namespace Rollback::ShowInput
{
namespace
{
using Packet = std::array<u8, 10>;

// Again this often without a change, for a window opened since and one that missed a change.
constexpr int REPEAT = 15;

u16 Port()
{
  const char* const text = std::getenv("PODRACE_INPUT_PORT");
  u16 port = 0;
  return text && TryParse(text, &port) ? port : 0;
}

void Put(u8* at, const GCPadStatus& pad)
{
  constexpr std::array<u16, 5> buttons{PAD_BUTTON_A, PAD_BUTTON_B, PAD_BUTTON_X, PAD_BUTTON_Y,
                                       PAD_BUTTON_START};
  at[0] = 0;
  for (std::size_t i = 0; i < buttons.size(); ++i)
    at[0] |= pad.button & buttons[i] ? 1 << i : 0;
  // The game takes L and R as held from here on, and not by their clicks (Launcher/gc/runtime/runtime.c).
  at[0] |= pad.triggerLeft > 22 ? 32 : 0;
  at[0] |= pad.triggerRight > 22 ? 64 : 0;
  at[1] = pad.stickX;
  // GameCube's goes up.
  at[2] = pad.stickY == 0 ? 255 : static_cast<u8>(256 - pad.stickY);
}
}  // namespace

void OnBoundary()
{
  static const u16 s_port = Port();
  if (!s_port)
    return;
  static std::optional<sf::UdpSocket> s_socket;
  if (!s_socket)
  {
    // A readout never holds the game up.
    s_socket.emplace();
    s_socket->setBlocking(false);
  }
  Packet now{'P', 'I', 'N', '1'};
  for (int port = 0; port < 2; ++port)
    Put(&now[4 + 3 * port], RawInputOverride(port).value_or(GCPadStatus{}));
  static Packet s_last{};
  static int s_since = 0;
  if (now == s_last && ++s_since < REPEAT)
    return;
  s_since = 0;
  s_last = now;
  (void)s_socket->send(now.data(), now.size(), sf::IpAddress::LocalHost, s_port);
}
}  // namespace Rollback::ShowInput
