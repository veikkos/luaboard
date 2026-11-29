-- json.lua: JSON decode/encode, built into the firmware (require("json")).
--
--   local t = json.decode('{"a": [1, 2, null], "b": "x"}')   -- t.a[3] == json.null
--   local s = json.encode({ name = "x", list = { 1, 2 } })
--
-- Objects become tables, arrays become sequences. JSON null decodes to
-- json.null (so arrays keep their length); encode accepts json.null and nil
-- values in arrays. An empty table encodes as {} unless marked with
-- json.array(t). Integers stay integers; other numbers are floats. Text
-- that isn't JSON decodes to nil and why; encoding what JSON can't hold
-- (a function, a table that contains itself, NaN) is an error. Inside a
-- task, decoding a big text gives the device back when the watchdog's time
-- runs low (other tasks may run meanwhile); outside one it has to fit.

local M = {}

M.null = setmetatable({}, { __tostring = function() return 'null' end })
local array_mt = {}
function M.array(t) return setmetatable(t or {}, array_mt) end

---------------------------------------------------------------- decode
-- The parser is in C (lua_json.c): d:step(n) parses until n more values
-- are in their containers, so a big text can wait for the next tick
-- between steps.

local decoder = sys._json_decoder
local STEP = 1000

-- Text from outside can be anything: bad text is nil, err, not an error.
function M.decode(s)
  if type(s) ~= 'string' then sys._error('json.decode needs a string, not ' .. type(s)) end
  local d = decoder(s, M.null, array_mt)
  while true do
    local ok, done, v = pcall(d.step, d, STEP)
    if not ok then return nil, done end
    if done then return v end
    if sys._watchdog_low() and in_task() and coroutine.isyieldable() then yield() end
  end
end

---------------------------------------------------------------- encode

local byte, concat = string.byte, table.concat

local escape_map = { ['"'] = '\\"', ['\\'] = '\\\\', ['\b'] = '\\b', ['\f'] = '\\f',
                     ['\n'] = '\\n', ['\r'] = '\\r', ['\t'] = '\\t' }
local function encode_string(s)
  return '"' .. s:gsub('[%c"\\]', function(c)
    return escape_map[c] or string.format('\\u%04x', byte(c))
  end) .. '"'
end

local function is_array(t)
  if getmetatable(t) == array_mt then return true end
  local n = #t
  if n == 0 then return false end
  local count = 0
  for _ in pairs(t) do count = count + 1 end
  return count == n
end

local encode_value
function encode_value(v, out, seen)
  local tv = type(v)
  if v == nil or v == M.null then out[#out + 1] = 'null'
  elseif tv == 'boolean' then out[#out + 1] = tostring(v)
  elseif tv == 'number' then
    if v ~= v or v == math.huge or v == -math.huge then sys._error('json: cannot encode ' .. tostring(v)) end
    out[#out + 1] = math.type(v) == 'integer' and tostring(v) or string.format('%.14g', v)
  elseif tv == 'string' then out[#out + 1] = encode_string(v)
  elseif tv == 'table' then
    if seen[v] then sys._error('json: cannot encode a table that contains itself') end
    seen[v] = true
    if is_array(v) then
      out[#out + 1] = '['
      for i = 1, #v do
        if i > 1 then out[#out + 1] = ',' end
        encode_value(v[i], out, seen)
      end
      out[#out + 1] = ']'
    else
      out[#out + 1] = '{'
      local first = true
      for k, val in pairs(v) do
        if type(k) ~= 'string' and type(k) ~= 'number' then sys._error('json: object keys must be strings') end
        if not first then out[#out + 1] = ',' end
        first = false
        out[#out + 1] = encode_string(tostring(k))
        out[#out + 1] = ':'
        encode_value(val, out, seen)
      end
      out[#out + 1] = '}'
    end
    seen[v] = nil
  else
    sys._error('json: cannot encode a ' .. tv)
  end
end

function M.encode(v)
  local out = {}
  encode_value(v, out, {})
  return concat(out)
end

return M
