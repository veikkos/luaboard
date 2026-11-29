/* json.decode's parser in C (see lua_json.c); json.lua wraps it. */
#pragma once

#include "lua.h"

/** sys._json_decoder(text, null, array_mt) -> decoder: d:step(n) parses on
 *  until n more values are in their containers: true, value when the text
 *  is done, false when there is more; bad text raises "json: ...". */
int lua_json_decoder(lua_State *L);
