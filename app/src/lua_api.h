/*
 * Hardware API exposed to Lua scripts: disp, adc, gpio, sys.
 * Reference: docs/LUA_API.md.
 */
#pragma once

#include <stdbool.h>

#include "lua.h"

void lua_api_register(lua_State *L);
/** Undo hardware changes a script made: GPIO it used, display brightness. */
void lua_api_release_hw(void);
/** A script has a pin pulsing (gpio.pwm): the PWM clock must run (no light sleep). */
bool lua_api_pwm_running(void);
/** The running app set its own brightness (disp.brightness): the setting waits for it to end. */
bool lua_api_own_brightness(void);
/** Has the script called a drawing function since its VM was created? */
bool lua_api_drew(void);
/** A flag argument: none or nil is def; anything but a boolean is an error. */
bool lua_api_optbool(lua_State *L, int idx, bool def);
/** A coordinate argument, clamped as every drawing call's is. */
int lua_api_coord(lua_State *L, int idx);
/** A module is about to draw on the screen for the script: it has drawn. */
void lua_api_drawing(void);
