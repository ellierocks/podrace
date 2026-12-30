// SPDX-License-Identifier: GPL-2.0-or-later
// Tells the launcher's input window what each player holds.
#pragma once
#include "pad-word.h"

void show_input_init(void);
// What both players hold in the step that is shown.
void show_input(const PadWord pads[2]);
