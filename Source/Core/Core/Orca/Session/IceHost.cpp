// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "Core/Orca/Session/IceHost.h"

#include <cctype>
#include <chrono>
#include <map>
#include <mutex>
#include <string_view>

#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#else
#include <arpa/inet.h>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>
#endif

#include <fmt/format.h>
#include <juice/juice.h>

#include "Common/CommonTypes.h"
#include "Common/Logging/Log.h"
#include "Common/SocketContext.h"
#include "Core/Orca/Profile.h"

namespace Orca::Net
{
namespace
{
using Clock = std::chrono::steady_clock;
using namespace std::chrono_literals;

// With `labels`, each distinct address becomes "<addrN>" (stable within the process) instead of
// "<address>", so a verbose log tells paths apart without revealing them.
std::string Scrub(std::string_view message, std::map<std::string, int>* labels = nullptr)
{
  std::string out;
  for (size_t i = 0; i < message.size();)
  {
    const char c = message[i];
    if (c == '"')
    {
      const size_t end = message.find('"', i + 1);
      out += "\"...\"";
      i = end == std::string_view::npos ? message.size() : end + 1;
      continue;
    }
    if (message.substr(i).starts_with("a=candidate:") ||
        message.substr(i).starts_with("candidate:"))
    {
      out += "<candidate>";
      break;
    }
    // A run of hex digits, dots and colons containing two dots or two colons: an address.
    size_t j = i;
    int dots = 0, colons = 0;
    while (j < message.size() && (std::isxdigit(static_cast<unsigned char>(message[j])) ||
                                  message[j] == '.' || message[j] == ':'))
    {
      dots += message[j] == '.';
      colons += message[j] == ':';
      ++j;
    }
    if (j > i && (dots >= 2 || colons >= 2))
    {
      if (labels)
      {
        const auto [it, added] = labels->try_emplace(std::string(message.substr(i, j - i)),
                                                     static_cast<int>(labels->size()) + 1);
        out += fmt::format("<addr{}>", it->second);
      }
      else
      {
        out += "<address>";
      }
      i = j;
      continue;
    }
    if (j > i)
    {
      out.append(message.substr(i, j - i));
      i = j;
      continue;
    }
    out += c;
    ++i;
  }
  return out;
}

// Tests only, ORCA_DIRECT_ICE_LOG=1: every libjuice line (debug level, no rate cap), logged at
// notice level so timestamps show what the ICE agent sent when.
bool IceLogVerbose()
{
  static const bool verbose = GetEnv("ORCA_DIRECT_ICE_LOG") == "1";
  return verbose;
}

void JuiceLog(juice_log_level_t level, const char* message)
{
  if (IceLogVerbose())
  {
    // libjuice logs under its own lock, one thread at a time.
    static std::map<std::string, int> labels;
    NOTICE_LOG_FMT(NETPLAY, "Orca direct link (ICE {}): {}", static_cast<int>(level),
                   Scrub(message ? message : "", &labels));
    return;
  }
  // A dead path makes every send fail: at most 10 lines a second.
  static Clock::time_point second{};
  static int lines = 0, dropped = 0;
  const auto now = Clock::now();
  if (now - second >= 1s)
  {
    if (dropped > 0)
      WARN_LOG_FMT(NETPLAY, "Orca direct link (ICE): {} more lines in that second", dropped);
    second = now;
    lines = dropped = 0;
  }
  if (++lines > 10)
  {
    ++dropped;
    return;
  }
  const std::string text = Scrub(message ? message : "");
  if (level >= JUICE_LOG_LEVEL_ERROR)
    ERROR_LOG_FMT(NETPLAY, "Orca direct link (ICE): {}", text);
  else if (level == JUICE_LOG_LEVEL_WARN)
    WARN_LOG_FMT(NETPLAY, "Orca direct link (ICE): {}", text);
  else
    DEBUG_LOG_FMT(NETPLAY, "Orca direct link (ICE): {}", text);
}
}  // namespace

void SetUpJuiceLogging()
{
  static std::once_flag once;
  std::call_once(once, [] {
    juice_set_log_handler(&JuiceLog);
    juice_set_log_level(IceLogVerbose() ? JUICE_LOG_LEVEL_DEBUG : JUICE_LOG_LEVEL_WARN);
  });
}

std::optional<std::string> Resolve(const std::string& host)
{
  addrinfo hints{};
  hints.ai_family = AF_INET;
  hints.ai_socktype = SOCK_DGRAM;
  addrinfo* result = nullptr;
  if (getaddrinfo(host.c_str(), nullptr, &hints, &result) != 0 || !result)
    return std::nullopt;
  char text[INET6_ADDRSTRLEN] = {};
  std::optional<std::string> out;
  for (const addrinfo* ai = result; ai && !out; ai = ai->ai_next)
  {
    if (ai->ai_family == AF_INET &&
        inet_ntop(AF_INET, &reinterpret_cast<const sockaddr_in*>(ai->ai_addr)->sin_addr, text,
                  sizeof(text)))
    {
      out = text;
    }
  }
  freeaddrinfo(result);
  return out;
}

void PrimeFirewall()
{
  Common::SocketContext context;
  for (const int family : {AF_INET, AF_INET6})
  {
#ifdef _WIN32
    const SOCKET s = socket(family, SOCK_DGRAM, IPPROTO_UDP);
    if (s == INVALID_SOCKET)
      continue;
#else
    const int s = socket(family, SOCK_DGRAM, IPPROTO_UDP);
    if (s < 0)
      continue;
#endif
    sockaddr_storage address{};
    socklen_t length;
    if (family == AF_INET)
    {
      auto* a = reinterpret_cast<sockaddr_in*>(&address);
      a->sin_family = AF_INET;
      a->sin_addr.s_addr = htonl(INADDR_ANY);
      length = sizeof(sockaddr_in);
    }
    else
    {
      auto* a = reinterpret_cast<sockaddr_in6*>(&address);
      a->sin6_family = AF_INET6;
      a->sin6_addr = in6addr_any;
      length = sizeof(sockaddr_in6);
    }
    const bool bound = bind(s, reinterpret_cast<const sockaddr*>(&address), length) == 0;
    if (bound)
    {
      // Also a receive (nothing waits for it), as a listening application would.
#ifdef _WIN32
      u_long nonblocking = 1;
      ioctlsocket(s, FIONBIO, &nonblocking);
#else
      fcntl(s, F_SETFL, fcntl(s, F_GETFL) | O_NONBLOCK);
#endif
      char byte;
      recv(s, &byte, 1, 0);
    }
#ifdef _WIN32
    closesocket(s);
#else
    close(s);
#endif
  }
}
}  // namespace Orca::Net
