// SPDX-License-Identifier: GPL-2.0-or-later
// How long wineserver leaves a program waiting, such as while it saves the
// registry 30 s after Wine starts (docs/pc-measurements.md, Small hitches in
// play). Needs no game:
//
//   x86_64-w64-mingw32-clang -O2 -o wine-stall.exe wine-stall.c
//   WINEPREFIX=<a copy of a prefix> wine wine-stall.exe 40
//
// It changes the registry, so that there is something to save. Take write
// permission off the prefix's folder after a second to see it as the launcher
// leaves it (pc/registry.rs), and give it back at the end.
#include <stdio.h>
#include <stdlib.h>
#include <windows.h>
int main(int argc, char **argv) {
  LARGE_INTEGER f, a, b, s;
  HKEY k;
  DWORD now = GetTickCount();
  QueryPerformanceFrequency(&f);
  RegCreateKeyExA(HKEY_LOCAL_MACHINE, "Software\\PodraceTest", 0, 0, 0,
                  KEY_ALL_ACCESS, 0, &k, 0);
  RegSetValueExA(k, "now", 0, REG_DWORD, (BYTE *)&now, 4);
  RegCloseKey(k);
  int secs = argc > 1 ? atoi(argv[1]) : 40;
  double worst = 0, at = 0;
  int over5 = 0;
  QueryPerformanceCounter(&s);
  for (;;) {
    QueryPerformanceCounter(&a);
    HANDLE e = OpenEventA(SYNCHRONIZE, FALSE, "podrace-none");
    if (e)
      CloseHandle(e);
    QueryPerformanceCounter(&b);
    double ms = (b.QuadPart - a.QuadPart) * 1e3 / f.QuadPart,
           t = (a.QuadPart - s.QuadPart) / (double)f.QuadPart;
    if (t > 3) {
      if (ms > worst)
        worst = ms, at = t;
      if (ms > 5)
        ++over5;
    }
    if (t > secs)
      break;
    Sleep(1);
  }
  printf("worst %.2f ms at %.1f s, %d over 5 ms\n", worst, at, over5);
}
