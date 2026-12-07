-- prelude.lua: built into the firmware, runs before every script.
-- Timers, tasks (coroutines) and network helpers. Returns the tick function
-- the firmware calls at sys.rate() Hz; it returns whether the script still has
-- anything to run (loop(), timers or tasks).

-- A wrong call is reported at the app's line that made it, not here
-- (sys._error looks past the built-in libraries' own frames).
local fail = sys._error
local function check(ok, msg) if not ok then fail(msg) end end

-- Under half of the tick's watchdog time is left. A loop of the built-in
-- libraries that calls the app's functions one after another (a burst of
-- messages, say) asks after each call and leaves the rest for the next tick
-- when it says so: the app can't make such a loop shorter itself. (Looks
-- sys._watchdog_left up at each call: tests stub it.)
function sys._watchdog_low() return sys._watchdog_left() < 500 end

---------------------------------------------------------------- timers
local timers, next_id = {}, 1
timer = {}

local function add_timer(ms, fn, every)
  check(type(ms) == 'number', 'timer: the time must be a number of ms')
  check(type(fn) == 'function', 'timer callback must be a function')
  local id = next_id; next_id = id + 1
  timers[id] = { at = sys.millis() + ms, every = every and ms or nil, fn = fn }
  return id
end
function timer.after(ms, fn) return add_timer(ms, fn, false) end
function timer.every(ms, fn)
  check(type(ms) ~= 'number' or ms >= 10, 'interval must be >= 10 ms')
  return add_timer(ms, fn, true)
end
function timer.cancel(id) if id ~= nil and id == id then timers[id] = nil end end   -- (nil, NaN: nothing to cancel)

------------------------------------------------------------------- text
-- disp.wrap(str, width, [scale]) -> lines: str broken at spaces into lines
-- disp.text draws at most `width` px wide. "\n" starts a new line; a word
-- longer than a line is cut.
local text_width = disp.text_width
local CHAR = '.[\128-\191]*'                  -- a byte and its UTF-8 continuation bytes
function disp.wrap(str, width, scale)
  str = tostring(str)
  check(math.type(width) == 'integer' and width > 0, 'disp.wrap: width must be a number of pixels')
  check(scale == nil or math.type(scale) == 'integer' and scale >= 1 and scale <= 8, 'disp.wrap: scale must be 1..8')
  local lines = {}
  if str == '' then return lines end
  local function fits(s) return text_width(s, scale) <= width end
  for para in (str .. '\n'):gmatch('(.-)\n') do
    local line = ''
    for word in para:gmatch('%S+') do
      if line ~= '' and fits(line .. ' ' .. word) then
        line = line .. ' ' .. word
      else
        if line ~= '' then lines[#lines + 1] = line end
        while not fits(word) do                   -- longer than a line: cut it
          local head = ''
          for ch in word:gmatch(CHAR) do
            if head ~= '' and not fits(head .. ch) then break end
            head = head .. ch
          end
          if head == word then break end            -- (one character wider than the line)
          lines[#lines + 1] = head
          word = word:sub(#head + 1)
        end
        line = word
      end
    end
    lines[#lines + 1] = line
  end
  return lines
end

---------------------------------------------------------------- tasks
-- task(fn, ...) runs fn as a coroutine. Inside a task, sleep(ms) and yield()
-- give the device back (no busy waiting), so network code can be written
-- top to bottom. Each tick resumes every task that is due.
--
-- An app's own coroutine running inside a task (a generator that fetches
-- pages, say) can wait too: its wait is passed up through coroutine.resume
-- to the task, and the coroutine goes on where it was once the task does.
local co_create, co_resume, co_yield, co_status, co_running =
  coroutine.create, coroutine.resume, coroutine.yield, coroutine.status, coroutine.running
local tasks, current = {}, nil
local PASS = {}                     -- yielded by a wait inside an app's coroutine

function task(fn, ...)
  check(type(fn) == 'function', 'task() needs a function')
  local args = table.pack(...)
  local t = { co = co_create(function() return fn(table.unpack(args, 1, args.n)) end), wake = 0 }
  tasks[#tasks + 1] = t
end

function in_task() return current ~= nil end

-- Give the device back until the task is resumed (current.wake says when).
local function suspend()
  if co_running() == current.co then co_yield() else co_yield(PASS) end
end

function sleep(ms)
  check(current, 'sleep() only works inside task()')
  current.wake = sys.millis() + (ms or 0)
  suspend()
end

function yield()
  check(current, 'yield() only works inside task()')
  current.wake = 0
  suspend()
end

-- resume() of an app's coroutine: a wait in it suspends the task around it
-- too, and the coroutine is resumed when the task is.
local function resume_passing(co, ...)
  local r = table.pack(co_resume(co, ...))
  while r[1] and r[2] == PASS and r.n == 2 and co_status(co) == 'suspended' do
    if not current then              -- (resumed outside a task: it can't wait)
      return false, 'sleep()/yield() only work inside task()'
    end
    suspend()
    r = table.pack(co_resume(co))
  end
  return table.unpack(r, 1, r.n)
end

coroutine.resume = resume_passing
function coroutine.wrap(fn)
  local co = co_create(fn)
  return function(...)
    local r = table.pack(resume_passing(co, ...))
    if not r[1] then coroutine.close(co) error(r[2], 0) end
    return table.unpack(r, 2, r.n)
  end
end

---------------------------------------------------------- socket methods
-- The waiting ones, on top of the non-blocking ones in C.
local sock = net._methods
net._methods = nil

-- Wait until a socket from net.connect() is connected.
function sock:wait_connected(timeout_ms)
  local deadline = sys.millis() + (timeout_ms or 5000)
  while true do
    local st, err = self:status()
    if st == 'connected' then return true end
    if st == 'closed' then return nil, 'cannot connect to ' .. self:peer() .. ': ' .. (err or 'failed') end
    if sys.millis() >= deadline then
      self:close()
      return nil, 'cannot connect to ' .. self:peer() .. ': ' .. (net.online() and 'timeout' or 'no network')
    end
    if current then yield() else return nil, 'wait_connected() needs task()' end
  end
end

-- Wait for a datagram on a socket from net.udp(): data, ip, port, or
-- nil, "timeout" (nil, "closed" if the socket is closed meanwhile). `max` as
-- in recv: a longer datagram is cut.
local udp = net._udp_methods
net._udp_methods = nil

function udp:wait(timeout_ms, max)
  local deadline = sys.millis() + (timeout_ms or 5000)
  while true do
    local data, ip, port = self:recv(max)
    if data then return data, ip, port end
    if ip then return nil, ip end
    if sys.millis() >= deadline then return nil, 'timeout' end
    if current then yield() else return nil, 'wait() needs task()' end
  end
end

---------------------------------------------------------- network state
-- net.on("online", fn(via)) / net.on("offline", fn()): told when the way
-- out changes ("wifi", "tether" or none), sampled once a tick, so a change
-- and its reversal within one tick give nothing. Not called for the state
-- when set: net.online() says that.
local net_kinds = { online = true, offline = true }
local net_handlers = {}
local net_last = select(2, net.online())

function net.on(kind, fn)
  check(net_kinds[kind], 'net.on: event is "online" or "offline"')
  check(fn == nil or type(fn) == 'function', 'net.on: the handler must be a function (or nil)')
  net_handlers[kind] = fn
end

-- Wait until the device is online: true, via, or nil, "timeout". No
-- timeout_ms: as long as it takes.
function net.wait_online(timeout_ms)
  local deadline = timeout_ms and sys.millis() + timeout_ms
  while true do
    local on, via = net.online()
    if on then return true, via end
    if deadline and sys.millis() >= deadline then return nil, 'timeout' end
    if current then yield() else return nil, 'wait_online() needs task()' end
  end
end

-- Send everything. Inside a task it waits for buffer space; outside it
-- gives up if the socket buffer is full.
function sock:write_all(data)
  local s = self
  local pos, tries = 1, 0
  while pos <= #data do
    local n, err = s:send(data:sub(pos))
    if not n then return nil, err end
    pos = pos + n
    if n == 0 then
      if current then yield()
      else
        tries = tries + 1
        if tries > 50 then return nil, 'socket buffer full' end
        sys.delay(1)
      end
    end
  end
  return true
end

-- Buffered reader: r:read(n, [timeout_ms]) returns exactly n bytes,
-- r:line([timeout_ms], [max]) one line without "\n" (nil, "line too long"
-- past max bytes, default 16 KiB), r:chunk([timeout_ms]) whatever has
-- arrived. They wait (inside a task) and return nil, "closed" at the end or
-- nil, "timeout": the time counts from the call, however the data trickles in.
function sock:reader()
  local s = self
  -- Unread data: head from pos on, then the chunks received since (joined
  -- into head only when needed, so a big body isn't copied for every chunk).
  local head, pos, parts, size = '', 1, {}, 0
  local nl = false                  -- one of parts has a "\n"
  local r = {}
  local function fill(deadline)
    if deadline and sys.millis() >= deadline then return nil, 'timeout' end
    local d, err = s:recv(4096)
    if not d then return nil, err end
    if d == '' then
      if not current then return nil, 'reader() needs task()' end
      yield()
    else
      parts[#parts + 1] = d
      size = size + #d
      nl = nl or d:find('\n', 1, true) ~= nil
    end
    return true
  end
  local function join()
    if #parts == 0 then return end
    if pos <= #head then table.insert(parts, 1, pos == 1 and head or head:sub(pos)) end
    head, pos, parts, nl = net._join(parts), 1, {}, false
  end
  local function take(n)              -- n bytes from head (joined), n <= its unread part
    local out = (pos == 1 and n == #head) and head or head:sub(pos, pos + n - 1)
    pos, size = pos + n, size - n
    if pos > #head then head, pos = '', 1 end
    return out
  end
  function r:read(n, timeout_ms)
    local deadline = timeout_ms and sys.millis() + timeout_ms
    while size < n do
      local ok, err = fill(deadline)
      if not ok then return nil, err end
    end
    join()
    return take(n)
  end
  -- Whatever has arrived (at least 1 byte), for reading until the peer closes.
  function r:chunk(timeout_ms)
    local deadline = timeout_ms and sys.millis() + timeout_ms
    while size == 0 do
      local ok, err = fill(deadline)
      if not ok then return nil, err end
    end
    join()
    return take(size)
  end
  function r:line(timeout_ms, max)
    local deadline = timeout_ms and sys.millis() + timeout_ms
    max = max or 16384
    while true do
      local i = head:find('\n', pos, true)
      if i and i - pos > max then i = nil end
      if i then return (take(i - pos + 1):sub(1, -2):gsub('\r$', '')) end
      if nl then join()
      elseif size > max then return nil, 'line too long (max ' .. max .. ' bytes)'
      else
        local ok, err = fill(deadline)
        if not ok then return nil, err end
      end
    end
  end
  return r
end

------------------------------------------------------------ ble helpers
-- ble.scan(fn, [opts]) calls fn(adv) for each device heard from, again
-- whenever it advertises something new, until ble.stop_scan(). Connections
-- get read/write/subscribe here, on top of the non-blocking ones in C.
local ble_scan_fn
local ble_subs = {}      -- connection -> { ["svc/chr"] = fn }: a subscription keeps its connection

function ble.scan(fn, opts)
  check(type(fn) == 'function', 'ble.scan() needs a function')
  check(opts == nil or type(opts) == 'table', 'ble.scan: opts must be a table')
  local active = opts and opts.active
  check(active == nil or type(active) == 'boolean', 'ble.scan: opts.active must be true or false')
  local ok, err = ble._scan(active == true)
  if not ok then return nil, err end
  ble_scan_fn = fn
  return true
end

function ble.stop_scan()
  ble_scan_fn = nil
  ble._stop_scan()
end

local function ble_wait(c, what, token, err)
  if not token then return nil, what .. ': ' .. err end
  while true do
    local st, res = c:_poll(token)
    if st == 'done' then return res end
    if st == 'error' then return nil, what .. ': ' .. res end
    yield()
  end
end

local function ble_key(svc, chr)
  local s, c = ble.uuid(svc), ble.uuid(chr)
  return s and c and s .. '/' .. c
end

local conn = ble._methods
ble._methods = nil

-- Wait until a connection from ble.connect() is up (and its services known).
function conn:wait_connected(timeout_ms)
  local deadline = sys.millis() + (timeout_ms or 20000)
  while true do
    local st, err = self:status()
    if st == 'connected' then return true end
    if st == 'closed' then
      return nil, 'cannot connect to ' .. self:addr() .. ': ' .. (err or 'failed'):gsub('^cannot connect: ', '')
    end
    if sys.millis() >= deadline then self:close() return nil, 'cannot connect to ' .. self:addr() .. ': timeout' end
    if current then yield() else return nil, 'wait_connected() needs task()' end
  end
end

function conn:read(svc, chr)
  check(current, 'read() only works inside task()')
  return ble_wait(self, 'read ' .. tostring(chr), self:_read(svc, chr))
end

function conn:write(svc, chr, data)
  check(current, 'write() only works inside task()')
  local ok, err = ble_wait(self, 'write ' .. tostring(chr), self:_write(svc, chr, data))
  if ok then return true end
  return nil, err
end

-- fn(data, chr, svc) for each notification (or indication) of the value.
function conn:subscribe(svc, chr, fn)
  check(type(fn) == 'function', 'subscribe() needs a function')
  check(current, 'subscribe() only works inside task()')
  local key = ble_key(svc, chr)
  local subs = ble_subs[self] or {}
  ble_subs[self] = subs
  if key then subs[key] = fn end          -- before asking: the first value can come at once
  local ok, err = ble_wait(self, 'subscribe ' .. tostring(chr), self:_subscribe(svc, chr, true))
  if ok then return true end
  if key then subs[key] = nil end
  if next(subs) == nil then ble_subs[self] = nil end
  return nil, err
end

function conn:unsubscribe(svc, chr)
  local key, subs = ble_key(svc, chr), ble_subs[self]
  if subs and key then subs[key] = nil end
  if subs and next(subs) == nil then ble_subs[self] = nil end
  if not current then return true end     -- (outside a task the device keeps sending; it's ignored)
  local ok, err = ble_wait(self, 'unsubscribe ' .. tostring(chr), self:_subscribe(svc, chr, false))
  if ok then return true end
  return nil, err
end

--------------------------------------------------------- browser login
-- browser.login(url, redirect, [title], [timeout_ms]) -> query string | nil, err
-- Asks the connected studio / CLI to open `url` in the computer's browser and
-- to catch the redirect to `redirect` (http://127.0.0.1:<port>/...). Waits
-- (inside a task) until the user has logged in, declined, or the timeout
-- (default 10 minutes) passes. See oauth.lua for the usual use.
function browser.login(url, redirect, title, timeout_ms)
  check(current, 'browser.login() only works inside task()')
  local id = browser._start(url, redirect, title)
  local deadline = sys.millis() + (timeout_ms or 600000)
  while true do
    local st, res = browser._poll(id)
    if st == 'done' then return res end
    if st ~= 'pending' then return nil, 'login cancelled' end
    if sys.millis() >= deadline then browser._cancel(id) return nil, 'login timed out' end
    sleep(250)
  end
end

---------------------------------------------------------- touch events
-- touch.on(kind, fn): the system tells presses from long presses (one
-- timing for every app and the menu), and each touch is one event, decided
-- by where it went down (the strip: a button; the screen: tap/hold/drag):
--   "press" fn("A"|"B"|"C")   let go before the long-press time
--   "long"  fn("A"|"C")       held that long (no "press" follows); holding
--                             B always leaves the app instead
--   "tap"   fn(x, y)          on the screen, let go before that time
--   "hold"  fn(x, y)          held in place on the screen that long
--   "drag"  fn(x, y, x0, y0, ended)  the finger went further than a tap's
--                             wiggle room: at each new (x, y), and once more
--                             where it was let go (ended true)
--   "swipe" fn(dir, x, y)     "up" "down" "left" "right", from (x, y): a drag
--                             let go away from where it started
-- fn nil removes the handler.
local touch_kinds = { press = true, long = true, tap = true, hold = true, drag = true, swipe = true }
local touch_handlers = {}

function touch.on(kind, fn)
  check(touch_kinds[kind], 'touch.on: kind is "press", "long", "tap", "hold", "drag" or "swipe"')
  check(fn == nil or type(fn) == 'function', 'touch.on: the handler must be a function (or nil)')
  touch_handlers[kind] = fn
end

------------------------------------------------------------------ tick
return function(now, dt)
  local via = select(2, net.online())
  if via ~= net_last then
    net_last = via
    local fn = net_handlers[via and 'online' or 'offline']
    if fn then fn(via) end
  end

  for _ = 1, 16 do
    local kind, a, b, c, d, e = touch._event()
    if not kind then break end
    local fn = touch_handlers[kind]
    if fn then fn(a, b, c, d, e) end
  end

  if ble_scan_fn then
    for _ = 1, 32 do                      -- each device at most once a tick
      local a = ble._adv()
      if not a or not ble_scan_fn then break end
      ble_scan_fn(a)
      if sys._watchdog_low() then break end   -- (the rest stays queued for the next tick)
    end
  end
  for c, subs in pairs(ble_subs) do
    -- Lost or closed: nothing more comes once what it sent before is out.
    -- Asked first: what it sent is queued before it reads closed, so a
    -- queue found empty after that is all of it.
    local closed = c:status() == 'closed'
    local empty = false                   -- (else the rest waits for the next tick)
    for _ = 1, 16 do
      local svc, chr, data = c:_notified()
      if not svc then empty = true break end
      local fn = subs[svc .. '/' .. chr]
      if fn then fn(data, chr, svc) end
      if sys._watchdog_low() then break end
    end
    if closed and empty then ble_subs[c] = nil end
  end

  local due = {}
  for id, t in pairs(timers) do if now >= t.at then due[#due + 1] = id end end
  table.sort(due)
  for _, id in ipairs(due) do
    local t = timers[id]
    if t then
      if t.every then t.at = math.max(t.at + t.every, now + 1) else timers[id] = nil end
      t.fn()
    end
  end

  local i = 1
  while i <= #tasks do
    local t = tasks[i]
    if now >= t.wake then
      current = t
      local ok, err = co_resume(t.co)
      current = nil
      if not ok then
        table.remove(tasks, i)
        error(err, 0)                     -- stops the script, shown on screen
      elseif co_status(t.co) == 'dead' then
        table.remove(tasks, i)
      else
        i = i + 1
      end
    else
      i = i + 1
    end
  end

  if type(loop) == 'function' then loop(dt) return true end
  -- false: the script has nothing left to do
  return next(timers) ~= nil or #tasks > 0 or ble_scan_fn ~= nil or next(ble_subs) ~= nil
    or next(touch_handlers) ~= nil or next(net_handlers) ~= nil
end
