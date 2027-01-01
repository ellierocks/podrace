// Copyright 2026 YouGame
// SPDX-License-Identifier: GPL-2.0-or-later

#include "InputCommon/StickShape.h"

#include <algorithm>
#include <cmath>
#include <string>
#include <vector>

#include "Common/StringUtil.h"

namespace InputCommon
{
namespace
{
using Point = std::array<double, 2>;

double Cross(const Point& a, const Point& b)
{
  return a[0] * b[1] - a[1] * b[0];
}

Point From(const Point& rest, const Point& place)
{
  return {place[0] - rest[0], place[1] - rest[1]};
}

bool IsValid(const StickShape& shape)
{
  for (std::size_t i = 0; i < 8; ++i)
  {
    const Point a = From(shape.rest, shape.ways[i]);
    const Point b = From(shape.rest, shape.ways[(i + 1) % 8]);
    const double long_a = std::hypot(a[0], a[1]), long_b = std::hypot(b[0], b[1]);
    // In order around the middle, with no two in line, and none so near that a touch would be full tilt.
    if (long_a < 0.25 * 32767 || Cross(a, b) < 0.25 * long_a * long_b ||
        a[0] * b[0] + a[1] * b[1] <= 0)
    {
      return false;
    }
  }
  return true;
}

// Where a good stick would be: 1 from the middle at the edge's eight points, and straight between them.
Point Straighten(const StickShape& shape, const Point& place)
{
  constexpr double half = 0.70710678118654752;
  static constexpr std::array<Point, 8> to{
      {{1, 0}, {half, half}, {0, 1}, {-half, half}, {-1, 0}, {-half, -half}, {0, -1}, {half, -half}}};
  const Point at = From(shape.rest, place);
  for (std::size_t i = 0; i < 8; ++i)
  {
    const std::size_t next = (i + 1) % 8;
    const Point a = From(shape.rest, shape.ways[i]);
    const Point b = From(shape.rest, shape.ways[next]);
    // As so much of the one way and so much of the next.
    const double whole = Cross(a, b);
    double one = Cross(at, b) / whole, two = Cross(a, at) / whole;
    if (one < 0 || two < 0)
      continue;
    const double past = std::max(one + two, 1.0);
    one /= past;
    two /= past;
    return {one * to[i][0] + two * to[next][0], one * to[i][1] + two * to[next][1]};
  }
  return {0, 0};
}

// "1:text" for ports 1 to 4.
std::optional<std::pair<std::size_t, std::string>> PortText(const std::string& entry)
{
  if (entry.size() < 3 || entry[0] < '1' || entry[0] > '4' || entry[1] != ':')
    return std::nullopt;
  return std::pair{static_cast<std::size_t>(entry[0] - '1'), entry.substr(2)};
}
}  // namespace

std::array<StickTuning, 4> ReadStickTunings(std::string_view shapes, std::string_view dead_zones)
{
  std::array<std::optional<StickShape>, 4> read_shapes;
  std::array<double, 4> read_zones{};
  for (const std::string& entry : SplitString(std::string(shapes), ';'))
  {
    const auto port = PortText(entry);
    std::array<double, 18> numbers{};
    const auto texts = port ? SplitString(port->second, ',') : std::vector<std::string>{};
    bool good = texts.size() == numbers.size();
    for (std::size_t i = 0; good && i < numbers.size(); ++i)
    {
      s16 number = 0;
      good = TryParse(texts[i], &number);
      numbers[i] = number;
    }
    StickShape shape{};
    if (good)
    {
      shape.rest = {numbers[0], numbers[1]};
      for (std::size_t i = 0; i < 8; ++i)
        shape.ways[i] = {numbers[2 + 2 * i], numbers[3 + 2 * i]};
    }
    if (!good || !IsValid(shape))
    {
      read_shapes = {};
      break;
    }
    read_shapes[port->first] = shape;
  }
  for (const std::string& entry : SplitString(std::string(dead_zones), ','))
  {
    const auto port = PortText(entry);
    u32 percent = 0;
    if (!port || !TryParse(port->second, &percent) || percent > 90)
    {
      read_zones = {};
      break;
    }
    read_zones[port->first] = percent / 100.0;
  }
  std::array<StickTuning, 4> tunings;
  for (std::size_t i = 0; i < tunings.size(); ++i)
    tunings[i] = {read_shapes[i], read_zones[i]};
  return tunings;
}

bool IsAnotherGamepad(std::string_view gamepads, int port, const std::vector<std::string>& devices)
{
  for (const std::string& entry : SplitString(std::string(gamepads), '\t'))
  {
    const auto of = PortText(entry);
    if (!of || of->first != static_cast<std::size_t>(port))
      continue;
    const std::string& wanted = of->second;
    // "SDL/0/"
    const std::size_t name = wanted.find('/', wanted.find('/') + 1);
    if (name == std::string::npos)
      return false;
    const std::string place = wanted.substr(0, name + 1);
    for (const std::string& device : devices)
    {
      if (device.starts_with(place))
        return device != wanted;
    }
  }
  return false;
}

void TuneStick(const StickTuning& tuning, u8* x, u8* y)
{
  const bool dead = tuning.dead_zone > GAME_DEAD_ZONE;
  if (!tuning.shape && !dead)
    return;
  const Point raw{*x - 128.0, *y - 128.0};
  Point at = tuning.shape ? Straighten(*tuning.shape, {raw[0] * 256, raw[1] * 256}) :
                            Point{raw[0] / STICK_FULL, raw[1] / STICK_FULL};
  if (dead)
  {
    // The game takes its own off what it gets, so at the end of the whole dead zone it gets that much.
    const double zone = (tuning.dead_zone - GAME_DEAD_ZONE) / (1 - GAME_DEAD_ZONE);
    const double tilt = std::hypot(at[0], at[1]);
    const double scale = tilt > zone ? (tilt - zone) / (1 - zone) / tilt : 0;
    at = {at[0] * scale, at[1] * scale};
  }
  const auto byte = [](double v) {
    return static_cast<u8>(std::clamp(128 + std::lround(v * STICK_FULL), 0L, 255L));
  };
  *x = byte(at[0]);
  *y = byte(at[1]);
}
}  // namespace InputCommon
