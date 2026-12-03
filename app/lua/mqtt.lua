-- mqtt.lua: MQTT 3.1.1 client, built into the firmware (require("mqtt")).
-- Upload your own mqtt.lua to replace it.
--
--   local mqtt = require("mqtt")
--   local c = mqtt.connect("mqtt://192.168.1.10:1883", {   -- or mqtts:// (TLS)
--     client_id = "weather-1", username = "u", password = "p",
--     will = { topic = "weather-1/status", payload = "offline", retain = true },
--     on_connect = function(c) c:publish("weather-1/status", "online", { retain = true }) end,
--   })
--   c:subscribe("weather-1/cmd/#", function(topic, msg) print(topic, msg) end)
--   c:publish("weather-1/temp", "21.5", { qos = 1 })
--
-- On Lua API 3 connect() returns the client at once and the client makes
-- the connection itself (c.error says why it isn't connected yet; on API 1
-- and 2 connect() makes the first one, in a task, or returns nil, err).
-- The client reconnects by itself (1, 2, 4 ... 30 s, at once when the
-- network comes back) and keeps its subscriptions. publish() while disconnected queues the message; the queue
-- is sent in order after reconnecting. QoS 1 messages that weren't confirmed
-- when the connection dropped are sent again (at-least-once: the backend may
-- see a duplicate). The queue lives in RAM: a script restart or reboot loses it.
--
-- connect() and waiting for QoS 1 confirmations need task(); QoS 0 publish
-- (and queueing) also works from timers and loop().

local M = {}

local CONNECT, CONNACK, PUBLISH, PUBACK = 0x10, 0x20, 0x30, 0x40
local SUBSCRIBE, SUBACK, UNSUBSCRIBE, UNSUBACK = 0x82, 0x90, 0xA2, 0xB0
local PINGREQ, DISCONNECT = 0xC0, 0xE0

local CONNACK_ERRORS = {
  [1] = 'unacceptable protocol version', [2] = 'client id rejected',
  [3] = 'server unavailable', [4] = 'bad user name or password', [5] = 'not authorized',
}

-------------------------------------------------------------- encoding

local function enc_len(n)                 -- remaining-length varint
  local out = {}
  repeat
    local b = n % 128
    n = n // 128
    if n > 0 then b = b | 0x80 end
    out[#out + 1] = string.char(b)
  until n == 0
  return table.concat(out)
end

local function packet(first, body) return string.char(first) .. enc_len(#body) .. body end
local function str(s) return string.pack('>s2', s) end

-- MQTT topic filter matching with + and #.
local function matches(filter, topic)
  local f, t = {}, {}
  for p in (filter .. '/'):gmatch('([^/]*)/') do f[#f + 1] = p end
  for p in (topic .. '/'):gmatch('([^/]*)/') do t[#t + 1] = p end
  for i = 1, #f do
    if f[i] == '#' then return true end
    if t[i] == nil then return false end
    if f[i] ~= '+' and f[i] ~= t[i] then return false end
  end
  return #t == #f
end
M.matches = matches

local fail = sys._error   -- a wrong call: the error points at the app's line

-- A flag option: true, false or left out.
local function flag(opts, k, where)
  local v = opts[k]
  if v ~= nil and type(v) ~= 'boolean' then fail(where .. ': opts.' .. k .. ' must be true or false') end
  return v
end

-- "mqtt://host[:port]", "mqtts://host[:port]" (TLS) or "host[:port]".
local function parse_url(url, opts)
  local scheme, host, port = tostring(url):match('^(mqtts?)://([^:/]+):?(%d*)$')
  if not host then host, port = tostring(url):match('^([^:/]+):?(%d*)$') end
  if not host then fail('bad broker address: ' .. tostring(url)) end
  local tls = scheme == 'mqtts' or opts.tls or opts.ca ~= nil or opts.cert_name ~= nil
  return host, tonumber(port) or opts.port or (tls and 8883 or 1883), tls
end

local function read_packet(r, timeout_ms, max)
  local first, err = r:read(1, timeout_ms)
  if not first then return nil, err end
  local len, mult, n = 0, 1, 0
  repeat
    local b = r:read(1)
    if not b then return nil, 'closed' end
    b = b:byte()
    len = len + (b & 0x7F) * mult
    mult = mult * 128
    n = n + 1
    if n == 4 and b & 0x80 ~= 0 then return nil, 'bad packet length from the broker' end
  until b & 0x80 == 0
  if len > max then return nil, 'packet too big (' .. len .. ' bytes, max_size ' .. max .. ')' end
  local body = len > 0 and r:read(len) or ''
  if not body then return nil, 'closed' end
  return first:byte(), body
end

---------------------------------------------------------------- client

local Client = {}
Client.__index = Client

function Client:_next_id()
  local id = self.pid
  self.pid = self.pid % 65535 + 1
  return id
end

function Client:_raw_send(bytes)
  local ok, err = self.sock:write_all(bytes)
  if not ok then self:_lost(err) return nil, err end
  self.last_send = sys.millis()
  return true
end

-- Put a message in the offline queue (bounded: the oldest is dropped).
function Client:_enqueue(msg, front)
  if self.max_queue <= 0 then return nil, 'not connected' end
  if front then table.insert(self.queue, 1, msg) else self.queue[#self.queue + 1] = msg end
  while #self.queue > self.max_queue do
    table.remove(self.queue, 1)
    self.dropped = self.dropped + 1
  end
  return true, 'queued'
end

-- Send one message now. QoS 1 messages stay in `pending` until PUBACK.
function Client:_send_msg(msg)
  local first = PUBLISH | (msg.qos << 1) | (msg.retain and 1 or 0)
  local body = str(msg.topic)
  local id
  if msg.qos == 1 then
    id = self:_next_id()
    body = body .. string.pack('>I2', id)
    self.pending[id] = msg
  end
  local ok, err = self:_raw_send(packet(first, body .. msg.payload))
  if not ok then return nil, err end
  return true, id
end

-- Send queued messages in order while connected.
function Client:_flush()
  while self.connected and #self.queue > 0 do
    local msg = table.remove(self.queue, 1)
    local ok = self:_send_msg(msg)
    if not ok then return end                     -- _lost() re-queued pending ones
  end
end

-- Connection gone (error, broker closed, keepalive timeout).
function Client:_lost(err)
  if not self.connected then return end
  self.connected = false
  self.gen = self.gen + 1                         -- stops this connection's reader
  self.sock:close()
  -- Unconfirmed QoS 1 messages go back to the front of the queue, in order.
  local ids = {}
  for id in pairs(self.pending) do ids[#ids + 1] = id end
  table.sort(ids, function(a, b) return a > b end)
  for _, id in ipairs(ids) do self:_enqueue(self.pending[id], true) end
  self.pending, self.acks = {}, {}                -- (subscriptions are sent again on reconnect)
  self.error = err
  if self.on_close then self.on_close(err) end
end

-- One connection attempt: TCP, CONNECT (with will), CONNACK. true, or nil,
-- why and whether the broker said no for good (not just "unavailable").
function Client:_open()
  local o = self.opts
  local s, err = net.connect(self.host, self.port, self.tls and { tls = true, ca = o.ca, cert_name = o.cert_name } or nil)
  if not s then return nil, err end
  local ok
  ok, err = s:wait_connected(o.timeout)
  if not ok then return nil, err end
  if self.closing then s:close() return nil, 'closed' end   -- close() while it waited

  local flags = (o.clean == false) and 0 or 0x02
  local tail = str(self.client_id)
  if o.will then
    local w = o.will
    flags = flags | 0x04 | ((w.qos or 0) << 3) | (w.retain and 0x20 or 0)
    tail = tail .. str(w.topic) .. str(tostring(w.payload or ''))
  end
  if o.username then flags = flags | 0x80; tail = tail .. str(o.username) end
  if o.password then flags = flags | 0x40; tail = tail .. str(o.password) end
  local body = str('MQTT') .. string.char(4, flags) .. string.pack('>I2', self.keepalive) .. tail
  ok, err = s:write_all(packet(CONNECT, body))
  if not ok then s:close() return nil, err end

  -- A half-dead broker may accept TCP and never answer: don't wait forever.
  local r = s:reader()
  local kind, ack = read_packet(r, o.timeout or 5000, 16)
  if self.closing then s:close() return nil, 'closed' end   -- close() while it waited
  if not kind or kind ~= CONNACK or #ack < 2 then s:close() return nil, 'no CONNACK from broker' end
  local rc = ack:byte(2)
  if rc ~= 0 then s:close() return nil, 'broker refused: ' .. (CONNACK_ERRORS[rc] or rc), rc ~= 3 end

  self.sock, self.reader = s, r
  self.connected, self.error = true, nil
  self.gen = self.gen + 1
  self.last_send, self.last_recv = sys.millis(), sys.millis()
  local gen = self.gen
  task(function() self:_read_loop(gen) end)

  -- Restore subscriptions, then send what was queued while offline.
  for _, sub in ipairs(self.subs) do self:_send_sub(sub) end
  self:_flush()
  if self.connected and self.on_connect then self.on_connect(self) end
  return true
end

-- Send a SUBSCRIBE for sub; the packet id, whose entry in `acks` goes when
-- the broker answers. nil if the connection was lost.
function Client:_send_sub(sub)
  local id = self:_next_id()
  self.acks[id] = sub
  if not self:_raw_send(packet(SUBSCRIBE, string.pack('>I2', id) .. str(sub.filter) .. string.char(sub.qos))) then
    return nil
  end
  return id
end

-- Wait (inside a task) for the broker's answer to packet `id`: true, nil
-- and "timeout", or "lost" when the connection dropped first.
function Client:_wait_ack(id)
  if not in_task() then return true end
  local deadline = sys.millis() + (self.opts.timeout or 5000)
  while self.acks[id] do
    if not self.connected then return 'lost' end
    if sys.millis() >= deadline then return nil, 'timeout' end
    yield()
  end
  if not self.connected then return 'lost' end    -- (_lost() let go of the acks)
  return true
end

local function remove(list, x)
  for i = #list, 1, -1 do if list[i] == x then table.remove(list, i) end end
end

-- A PUBLISH body: qos, topic, packet id (qos > 0), payload. Errors on a
-- body too short for its own lengths.
local function parse_publish(kind, body)
  local qos = (kind >> 1) & 3
  local topic, pos = string.unpack('>s2', body)
  local id
  if qos > 0 then id, pos = string.unpack('>I2', body, pos) end
  return qos, topic, id, body:sub(pos)
end

-- Incoming packets for one connection (generation `gen`).
function Client:_read_loop(gen)
  local r = self.reader
  while self.connected and self.gen == gen do
    local kind, body = read_packet(r, nil, self.max_size)
    if self.gen ~= gen then return end            -- a newer connection took over
    if not kind then self:_lost(body or 'closed') return end
    self.last_recv = sys.millis()
    local t = kind & 0xF0
    if t == PUBLISH then
      local ok, qos, topic, id, payload = pcall(parse_publish, kind, body)
      if not ok then self:_lost('bad PUBLISH from the broker') return end
      if qos == 1 then self:_raw_send(string.char(PUBACK, 2) .. string.pack('>I2', id)) end
      for _, s in ipairs(self.subs) do
        if matches(s.filter, topic) then s.fn(topic, payload) end
      end
    elseif t == PUBACK or t == SUBACK or t == UNSUBACK then
      if #body < 2 or (t == SUBACK and #body < 3) then self:_lost('bad ack from the broker') return end
      local id = string.unpack('>I2', body)
      if t == PUBACK then
        self.pending[id] = nil
      else
        local sub = self.acks[id]
        self.acks[id] = nil
        if t == SUBACK and type(sub) == 'table' and body:byte(3) == 0x80 then   -- refused
          sub.refused = true
          remove(self.subs, sub)
        end
      end
    end                                           -- PINGRESP: last_recv updated above
    -- A burst read in one go: the rest in the next tick once the callbacks
    -- have used up half of this one's watchdog time.
    if sys._watchdog_low() then yield() end
  end
end

-- Keepalive pings, dead-connection detection, reconnecting with back-off.
-- A lost network ends the connection by itself (net.connect's connections
-- end with the Wi-Fi they went over; the tether's with the tether), which
-- the reader notices. Not connected: while Wi-Fi is on its way back it waits
-- for it, and once there is a network again after none it tries at once,
-- with the back-off from the start (with no network set up at all it tries
-- on its back-off: the simulator's connections then still go out, as
-- net.connect's do). `first`: the first connection is still to be made
-- (Lua API 3), so the loop makes it, and a refusal is final.
function Client:_supervise(first)
  local backoff, due = 1000, first and 0 or nil   -- due: the next try's sys.millis()
  local offline = false                           -- no network since the last try
  while not self.closing do
    local now = sys.millis()
    if self.connected then
      due = nil
      if self.keepalive == 0 then                 -- off: no pings, no timeout
      elseif now - self.last_recv > self.keepalive * 1500 then
        self:_lost('keepalive timeout (broker silent)')
      elseif now - self.last_send >= self.keepalive * 500 then
        self:_raw_send(string.char(PINGREQ, 0))
      end
      sleep(500)
    elseif self.opts.reconnect == false then
      return
    else
      local online = net.online()
      due = due or now + backoff                  -- just lost: the first try after the back-off
      if not online then offline = true end
      if not online and net.wifi() == 'connecting' then
        sleep(500)                                -- Wi-Fi on its way back: wait for it
      elseif now >= due or (online and offline) then
        if online and offline then backoff = 1000 end
        offline = false
        local ok, err, final = self:_open()
        if ok then
          first, backoff, due = false, 1000, nil
        elseif first and final then
          self.refused, self.error, self.closing = err, err, true   -- retrying won't help
          if self.on_close then self.on_close(err) end
          return
        else
          if not self.closing then self.error = err end
          backoff = math.min(backoff * 2, 30000)
          due = sys.millis() + backoff
        end
      else
        sleep(math.min(500, due - now))
      end
    end
  end
end

-------------------------------------------------------------- public API

function Client:publish(topic, payload, opts)
  opts = opts or {}
  local qos = opts.qos or 0
  if qos ~= 0 and qos ~= 1 then fail('qos must be 0 or 1') end
  local msg = { topic = topic, payload = tostring(payload or ''), qos = qos, retain = flag(opts, 'retain', 'publish') or false }
  if self.closing then return nil, 'closed' end
  if not self.connected or #self.queue > 0 then   -- keep order behind queued messages
    local ok, err = self:_enqueue(msg)
    self:_flush()
    return ok, err
  end
  local ok, id = self:_send_msg(msg)
  if not ok then return self:_enqueue(msg) end    -- lost while sending: keep it
  if qos == 1 and in_task() then                  -- wait for PUBACK
    local deadline = sys.millis() + (opts.timeout or 5000)
    while self.pending[id] do
      if not self.connected then return true, 'queued' end   -- re-queued by _lost()
      if sys.millis() >= deadline then return nil, 'timeout' end
      yield()
    end
  end
  return true
end

function Client:subscribe(filter, fn, qos)
  if type(filter) ~= 'string' or filter == '' then fail('subscribe needs a topic filter') end
  if type(fn) ~= 'function' then fail('subscribe needs a callback') end
  qos = qos or 0
  if qos ~= 0 and qos ~= 1 then fail('qos must be 0 or 1') end
  local sub = { filter = filter, fn = fn, qos = qos }
  self.subs[#self.subs + 1] = sub
  if not self.connected then return true, 'queued' end      -- sent on (re)connect
  local id = self:_send_sub(sub)
  if not id then return true, 'queued' end
  local ok, err = self:_wait_ack(id)
  if ok == 'lost' then return true, 'queued' end
  if not ok then return nil, err end
  if sub.refused then return nil, 'refused by the broker' end
  return true
end

-- Stop the messages of a filter: every callback subscribe() gave it.
function Client:unsubscribe(filter)
  if type(filter) ~= 'string' then fail('unsubscribe needs a topic filter') end
  local found = false
  for i = #self.subs, 1, -1 do
    if self.subs[i].filter == filter then table.remove(self.subs, i) found = true end
  end
  if not found or not self.connected then return true end
  local id = self:_next_id()
  self.acks[id] = true
  if not self:_raw_send(packet(UNSUBSCRIBE, string.pack('>I2', id) .. str(filter))) then return true end
  local ok, err = self:_wait_ack(id)
  if not ok then return nil, err end
  return true
end

-- Disconnect cleanly (the broker does NOT publish the will) and stop reconnecting.
function Client:close()
  self.closing = true
  if self.connected then
    self.sock:write_all(string.char(DISCONNECT, 0))
    self.connected = false
    self.gen = self.gen + 1
    self.sock:close()
    self.error = 'closed by script'
    if self.on_close then self.on_close('closed by script') end
  end
end

function Client:queued() return #self.queue end

-- Connect to a broker. Lua API 3 with reconnect on: returns the client at
-- once and the client connects by itself (c.error says why it isn't yet;
-- c.refused if the broker says no for good).
-- Otherwise: inside task(), one try, a client or nil, error.
-- opts: client_id, username, password, keepalive (s, default 60),
--       clean (default true), timeout (ms, default 5000),
--       will = { topic, payload, qos, retain }, tls, ca (PEM), cert_name,
--       reconnect (default true), queue (max queued messages, default 100; 0 = off),
--       max_size (biggest packet taken from the broker, default 64 KiB),
--       on_connect, on_close (as c.on_connect, c.on_close: set before the
--       first connection, so on_connect(c) is called for it too)
function M.connect(url, opts)
  opts = opts or {}
  local keep = sys._app_lua_api() >= 3 and opts.reconnect ~= false   -- returns at once, keeps trying
  if not keep and not in_task() then fail('mqtt.connect() must be called inside task()') end
  for _, k in ipairs({ 'tls', 'clean', 'reconnect' }) do flag(opts, k, 'mqtt.connect') end
  local ka = opts.keepalive
  if ka ~= nil and (math.type(ka) ~= 'integer' or ka < 0 or ka > 65535) then
    fail('mqtt.connect: opts.keepalive must be whole seconds, 0..65535 (0 = off)')
  end
  for _, k in ipairs({ 'on_connect', 'on_close' }) do
    if opts[k] ~= nil and type(opts[k]) ~= 'function' then fail('mqtt.connect: opts.' .. k .. ' must be a function') end
  end
  local cn = opts.cert_name
  if cn ~= nil and (type(cn) ~= 'string' or #cn == 0 or #cn > 253 or cn:find('\0', 1, true)) then
    fail('mqtt.connect: opts.cert_name must be a name of 1 to 253 characters')
  end
  local host, port, tls = parse_url(url, opts)
  -- The default id is the board's own, so two boards running the same app
  -- don't push each other off the broker.
  local c = setmetatable({
    host = host, port = port, tls = tls, opts = opts,
    client_id = opts.client_id or ('luaboard-' .. sys.info().id),
    keepalive = opts.keepalive or 60,
    max_queue = opts.queue or 100,
    max_size = opts.max_size or 64 * 1024,
    connected = false, closing = false, gen = 0, pid = 1,
    subs = {}, pending = {}, acks = {}, queue = {}, dropped = 0,
    on_connect = opts.on_connect, on_close = opts.on_close,
  }, Client)
  if keep then
    task(function() c:_supervise(true) end)
    return c
  end
  local ok, err = c:_open()
  if not ok then return nil, err end
  task(function() c:_supervise() end)
  return c
end

return M
