#!/usr/bin/env python3
"""Drive the fixture through the X server, without WebDriver or DOM injection."""

import ctypes as C
from ctypes.util import find_library
import sys
from time import sleep

x, y, scale = map(float, sys.argv[1:])
x11 = C.CDLL(find_library("X11"))
xtst = C.CDLL(find_library("Xtst"))
x11.XOpenDisplay.argtypes = [C.c_char_p]
x11.XOpenDisplay.restype = C.c_void_p
x11.XFlush.argtypes = [C.c_void_p]
x11.XCloseDisplay.argtypes = [C.c_void_p]
x11.XKeysymToKeycode.argtypes = [C.c_void_p, C.c_ulong]
x11.XKeysymToKeycode.restype = C.c_uint
xtst.XTestFakeMotionEvent.argtypes = [C.c_void_p, C.c_int, C.c_int, C.c_int, C.c_ulong]
for name in ("XTestFakeButtonEvent", "XTestFakeKeyEvent"):
    getattr(xtst, name).argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]
display = x11.XOpenDisplay(None)
if not display:
    sys.exit("could not open X display")

def send(operation, *args):
    if not operation(display, *args, 0):
        raise RuntimeError("XTEST event rejected")
    x11.XFlush(display)
    sleep(0.12)

def click(button):
    send(xtst.XTestFakeButtonEvent, button, 1)
    send(xtst.XTestFakeButtonEvent, button, 0)

def move(dx, dy):
    send(xtst.XTestFakeMotionEvent, -1, round((x + dx) * scale), round((y + dy) * scale))

try:
    for dx, dy in ((20, 55), (85, 110), (100, 115)):
        move(dx, dy)
    click(1)
    key = x11.XKeysymToKeycode(display, ord("a"))
    if not key:
        raise RuntimeError("X11 keyboard layout has no 'a'")
    send(xtst.XTestFakeKeyEvent, key, 1)
    send(xtst.XTestFakeKeyEvent, key, 0)
    click(4)  # One discrete vertical wheel notch up.
    move(90, 180)
    click(1)
finally:
    x11.XCloseDisplay(display)
