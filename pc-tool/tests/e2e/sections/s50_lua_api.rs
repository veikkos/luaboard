//! The Lua API's own rules: wrong calls point at the app's line, flags are
//! booleans, sys.exit() leaves at once, an app's coroutine can wait inside
//! a task, the board has an id of its own, a stream reader keeps its
//! timeout and a line's limit, json.decode yields in a task, gpio writes
//! only outputs, text aligns and wraps, sys.date formats, and math.random is
//! seeded per VM.

use crate::harness::{grep, T};

const GEN_LUA: &str = r#"R = {}
task(function()
  local gen = coroutine.wrap(function()
    for i = 1, 3 do sleep(10) coroutine.yield(i) end
    R.inside = in_task()
  end)
  local got = {}
  for v in gen do got[#got + 1] = v end
  R.got = table.concat(got, ",")
  local co = coroutine.create(function() yield() return "back" end)
  local ok, v = coroutine.resume(co)
  R.resumed = tostring(ok) .. " " .. tostring(v)
end)
OUTSIDE = coroutine.wrap(function() sleep(10) end)
function loop() end
"#;

pub fn run(t: &mut T) {
    t.say("== lua api: errors at the app's line, flags, sys.exit, coroutines in tasks, sys.info().id");
    t.wipe();
    t.boot();

    for (code, want) in [
        ("do sleep(1) end", "eval:1: sleep() only works inside task()"),
        ("local x = 1 timer.every(5, print)", "eval:1: interval must be >= 10 ms"),
        (r#"do require("http").get("http://127.0.0.1/") end"#, "eval:1: http.request() must be called inside task()"),
        (r#"do require("http").parse_url("ftp://x") end"#, "eval:1: url must start with http:// or https://: ftp://x"),
        (r#"do require("json").encode({ f = print }) end"#, "eval:1: json: cannot encode a function"),
        (r#"do touch.on("poke", print) end"#, r#"eval:1: touch.on: kind is "press""#),
        ("do gpio.write(9, 1) end", "eval:1: GPIO9 isn't an output: gpio.mode(9, gpio.OUT) first"),
        ("do gpio.mode(9, gpio.IN) gpio.toggle(9) end", "eval:1: GPIO9 isn't an output"),
        ("do disp.wrap('x', 0) end", "eval:1: disp.wrap: width must be a number of pixels"),
        (
            r#"do disp.text(0, 0, "x", nil, nil, nil, "middle") end"#,
            "eval:1: bad argument #7 to 'text' (invalid option 'middle')",
        ),
        (r#"do sys.date("%Q", 0) end"#, "eval:1: bad argument #1 to 'date' (a % the format doesn't know"),
        (r#"do sys.date("%Y", "x") end"#, "eval:1: bad argument #2 to 'date'"),
        ("return sleep(1)", "sleep() only works inside task()"), // a tail call: no line of the app left
    ] {
        let v = t.eval(code);
        let builtin = ["prelude", "http.lua", "json.lua"].iter().any(|f| v.contains(f));
        t.check(v.contains(want) && !builtin, &format!("a wrong call reports the app's line: {want}"), |_| {
            format!("{code}: {v}")
        });
    }

    let v = t.eval("gpio.mode(9, gpio.OUT) gpio.write(9, 1) return gpio.toggle(9)");
    t.check(v == "0", "gpio.write and toggle on an output", |_| format!("output: {v}"));

    let v = t.eval("timer.cancel(nil) timer.cancel(0/0) timer.cancel(12345) return 'ok'");
    t.check(v == "ok", "timer.cancel of nil or an unknown id does nothing", |_| format!("cancel: {v}"));

    for code in [
        "disp.rect(0, 0, 5, 5, 0xFFFFFF, 0)",
        "disp.circle(5, 5, 3, 0xFFFFFF, 1)",
        "disp.keep_awake(0)",
        "disp.sleep(0)",
        "sys.keep_on(1)",
        r#"crypto.base64("a", 1)"#,
    ] {
        let v = t.eval(code);
        t.check(v.contains("boolean expected"), &format!("a flag must be a boolean: {code}"), |_| {
            format!("{code}: {v}")
        });
    }
    let v = t.eval(r#"net.connect("127.0.0.1", 1, { tls = 1 })"#);
    t.check(v.contains("opts.tls must be true or false"), "net.connect: opts.tls is a boolean", |_| {
        format!("tls: {v}")
    });
    let v = t.eval("do ble.scan(print, { active = 1 }) end");
    t.check(
        v.contains("eval:1: ble.scan: opts.active must be true or false"),
        "ble.scan: opts.active is a boolean",
        |_| format!("active: {v}"),
    );
    let v = t.eval("disp.keep_awake(true), disp.keep_awake(false), disp.rect(0, 0, 2, 2, 1, true)");
    t.check(v == "true\tfalse", "true and false still work", |_| format!("flags: {v}"));

    // disp.text centered on x or ending at x, each line by itself: the same
    // pixels as drawn at the left edges worked out by hand.
    t.eval(
        r#"function SHOT() local a = {} for y = 0, 15 do for x = 120, 200 do
  a[#a + 1] = disp.get(x, y) ~= 0 and 1 or 0 end end return table.concat(a) end"#,
    );
    let v = t.eval(
        r#"disp.clear() local w = disp.text(160, 0, "abc\nlonger", nil, 1, nil, "center") local a = SHOT()
disp.clear() disp.text(151, 0, "abc") disp.text(142, 8, "longer") local ok1 = a == SHOT()
disp.clear() disp.text(200, 0, "abc", nil, 1, nil, "right") a = SHOT()
disp.clear() disp.text(183, 0, "abc") return w, ok1, a == SHOT()"#,
    );
    t.check(v == "35\ttrue\ttrue", "disp.text: center and right alignment", |_| format!("align: {v}"));
    let v = t.eval(
        r#"local function w(...) return table.concat(disp.wrap(...), "|") end
return w("the quick brown fox", 60), w("abcdefghijklmnop", 30), w("a\n\nb  c", 100),
  w("ääääää", 17), w("ab cd", 23, 2), #disp.wrap("", 50)"#,
    );
    t.check(
        v == "the quick|brown fox\tabcde|fghij|klmno|p\ta||b c\täää|äää\tab|cd\t0",
        "disp.wrap: lines that fit the width, long words cut, UTF-8 and scale counted",
        |_| format!("wrap: {v}"),
    );
    let v = t.eval(r#"sys.date("%Y-%m-%d %H:%M %a %-d %b %Z %z", 1772348707, "EET-2EEST,M3.5.0/3,M10.5.0/4")"#);
    t.check(v == "2026-03-01 09:05 Sun 1 Mar EET +0200", "sys.date with a format", |_| format!("date: {v}"));

    let rnd = t.eval("math.random(0)");
    let id = t.eval("sys.info().id");
    t.check(grep("^[0-9a-f]{12}$", &id), "sys.info().id: 12 hex digits", |_| format!("id: {id}"));

    t.write("gen.lua", GEN_LUA);
    t.e(&["put", &t.path("gen.lua"), "--app", "co", "--run", "gen.lua"]);
    t.advance(200);
    let v = t.eval("R.got, R.inside, R.resumed");
    t.check(v == "1,2,3\ttrue\ttrue back", "an app's coroutine inside a task can sleep and yield", |_| {
        format!("generator: {v}")
    });
    let v = t.eval("OUTSIDE()");
    t.check(v.contains("sleep() only works inside task()"), "... but not outside one", |_| format!("outside: {v}"));

    // A reader over a socket that always has data (one byte at a time, 2 ms
    // apart) still times out; a line with no end is an error, not the heap.
    t.eval(
        r#"R2 = nil task(function()
  local s = net.connect("127.0.0.1", 1)
  local reader = s.reader
  s:close()
  local ok, err = reader({ recv = function() sys.delay(2) return "x" end }):read(100000, 20)
  local l, lerr = reader({ recv = function() return ("y"):rep(4096) end }):line(nil, 1000)
  R2 = tostring(ok) .. " " .. tostring(err) .. " / " .. tostring(l) .. " " .. tostring(lerr)
end)"#,
    );
    let ok = t.wait_lua(2.0, "R2 ~= nil");
    let v = t.eval("R2");
    t.check(
        ok && v == "nil timeout / nil line too long (max 1000 bytes)",
        "a reader keeps its timeout and line limit",
        |_| format!("reader: {v}"),
    );

    // json.decode in a task waits for the next tick when the watchdog's time
    // runs low (here: always, sys._watchdog_left stubbed), and the result is
    // the same; another task runs meanwhile.
    let v = t.eval("sys._watchdog_left()");
    let left: i64 = v.parse().unwrap_or(-1);
    t.check((1..=1000).contains(&left), "sys._watchdog_left: what's left of the call's 1000 ms", |_| {
        format!("left: {v}")
    });
    t.eval(
        r#"R3 = nil task(function()
  local json, real = require("json"), sys._watchdog_left
  local text = "[" .. ("[1,2],"):rep(1500) .. "3]"
  local ticks = 0
  task(function() while not R3 do ticks = ticks + 1 yield() end end)
  sys._watchdog_left = function() return 0 end
  local t = json.decode(text)
  sys._watchdog_left = real
  local fast = json.decode(text)
  R3 = #t .. " " .. t[1500][2] .. " " .. tostring(ticks >= 4) .. " " .. #fast
end)"#,
    );
    let ok = t.wait_lua(2.0, "R3 ~= nil");
    let v = t.eval("R3");
    t.check(ok && v == "1501 2 true 1501", "json.decode in a task gives the device back when time runs low", |_| {
        format!("decode: {v}")
    });
    json_decode(t);

    // Fills write exactly their pixels: an odd x and width, a color whose two
    // bytes differ, a rect clipped on both sides, the whole screen.
    let v = t.eval(
        r#"disp.clear(0x123456) local full = disp.get(0, 0) == disp.get(319, 239) and disp.get(0, 0) ~= 0
disp.clear(0x000000)
disp.rect(3, 10, 5, 2, 0x123456, true)
disp.rect(-4, 20, 330, 1, 0xFFFFFF, true)
local c = disp.get(3, 10)
return disp.get(2, 10) == 0, c ~= 0, disp.get(7, 11) == c, disp.get(8, 11) == 0, disp.get(3, 12) == 0,
  disp.get(0, 20) == disp.get(319, 20) and disp.get(0, 20) ~= 0, disp.get(0, 21) == 0, full"#,
    );
    t.check(
        v == "true\ttrue\ttrue\ttrue\ttrue\ttrue\ttrue\ttrue",
        "disp.rect and disp.clear fill exactly their pixels (odd x and width, clipped, whole screen)",
        |_| format!("fill: {v}"),
    );

    // sys.exit() in the top-level code: nothing after it runs, not even setup().
    t.write(
        "bye.lua",
        "print(\"top\")\nsys.exit()\nerror(\"still running\")\nfunction setup() error(\"setup ran\") end\n",
    );
    let out = t.e(&["put", &t.path("bye.lua"), "--app", "co", "--run", "bye.lua"]);
    t.advance(100);
    let ok = !out.contains("still running") && t.info("running") == "-" && t.shot("bye.ppm").red_pixels() < 5000;
    t.check(ok, "sys.exit() in the top-level code leaves at once, without an error", |t| {
        format!("put: {out}; running: {}", t.info("running"))
    });
    t.write("caught.lua", "function loop()\n  pcall(sys.exit)\n  error(\"after the pcall\")\nend\n");
    let out = t.e(&["put", &t.path("caught.lua"), "--app", "co", "--run", "caught.lua"]);
    t.advance(200);
    let ok = t.info("running") == "-" && t.shot("caught.ppm").red_pixels() < 5000;
    t.check(ok, "a pcall around sys.exit() doesn't keep the app going", |t| {
        format!("put: {out}; running: {}", t.info("running"))
    });

    let v = t.eval("error('still an error')");
    t.check(v.contains("still an error"), "after sys.exit(), an EVAL's error is still an error", |_| {
        format!("eval: {v}")
    });

    t.stop();
    t.boot();
    let again = t.eval("sys.info().id");
    t.check(again == id, "the id is the same after a restart", |_| format!("id {id}, then {again}"));
    let rnd2 = t.eval("math.random(0)");
    t.check(rnd != rnd2, "math.random draws other numbers after a restart", |_| format!("{rnd}, then {rnd2}"));
}

/// json.decode, case by case: what each text decodes to (SHOW: integers
/// end in i, floats in f, json.null is null, a marked empty array is [])
/// or the error it gives, line and position included.
fn json_decode(t: &mut T) {
    t.eval(
        r#"JSON = require("json")
local marked = getmetatable(JSON.array())
function SHOW(v)
  if v == JSON.null then return "null" end
  local ty = type(v)
  if ty == "number" then return tostring(v) .. (math.type(v) == "integer" and "i" or "f") end
  if ty == "string" then return '"' .. v:gsub('[%c"\\\128-\255]', function(c) return "\\" .. c:byte() end) .. '"' end
  if ty ~= "table" then return tostring(v) end
  if #v > 0 or getmetatable(v) == marked then
    local p = {} for i = 1, #v do p[i] = SHOW(v[i]) end return "[" .. table.concat(p, ",") .. "]"
  end
  local keys = {} for k in pairs(v) do keys[#keys + 1] = k end table.sort(keys)
  local p = {} for i, k in ipairs(keys) do p[i] = k .. "=" .. SHOW(v[k]) end return "{" .. table.concat(p, ",") .. "}"
end
function DEC(s) local v, err = JSON.decode(s) if v == nil then return "nil " .. tostring(err) end return SHOW(v) end"#,
    );
    let cases: &[(&str, &str)] = &[
        (r#"{"a":[1,2.5,null],"b":{"c":"x"},"d":true,"e":false}"#, r#"{a=[1i,2.5f,null],b={c="x"},d=true,e=false}"#),
        ("[]", "[]"),
        ("{}", "{}"),
        (" \t\r\n[ 1 ,\n 2 ]\n ", "[1i,2i]"),
        ("[0,-0,1.0,2.5,-3,1e3,1E-2,1.,007,-0.0]", "[0i,0i,1i,2.5f,-3i,1000i,0.01f,1i,7i,0i]"),
        ("12345678901234567890", "1.2345678901235e+19f"),
        (r#"["a\"b\\c\/d", "\b\f\n\r\t"]"#, r#"["a\34b\92c/d","\8\12\10\13\9"]"#),
        (
            concat!(
                r#"["\"#, "u00e4", r#"\"#, "u20ac", r#"", "\"#, "ud83d", r#"\"#, "ude00", r#"", "\"#, "ud800x", r#""]"#
            ),
            r#"["\195\164\226\130\172","\240\159\152\128","\237\160\128x"]"#,
        ),
        ("\"caf\u{e9} \u{1f600}\"", r#""caf\195\169 \240\159\152\128""#),
        ("[[[[[1]]]]]", "[[[[[1i]]]]]"),
        (r#"{"a":1,"a":2,"b":null}"#, "{a=2i,b=null}"),
        ("42", "42i"),
        (r#""s""#, r#""s""#),
        ("null", "null"),
        ("", "nil json: unexpected end at line 1 (position 1)"),
        (r#"{"a":"#, "nil json: unexpected end at line 1 (position 6)"),
        ("[1,]", "nil json: unexpected ']' at line 1 (position 4)"),
        ("[1 2]", "nil json: ',' or ']' expected at line 1 (position 4)"),
        (r#"{"a" 1}"#, "nil json: ':' expected at line 1 (position 6)"),
        ("{a:1}", "nil json: object key expected at line 1 (position 2)"),
        (r#"{"a":1 "b"}"#, "nil json: ',' or '}' expected at line 1 (position 8)"),
        (r#""abc"#, "nil json: unterminated string at line 1 (position 1)"),
        (r#""\x""#, "nil json: bad escape at line 1 (position 2)"),
        (r#""\u12""#, "nil json: bad \\u escape at line 1 (position 2)"),
        ("[1] x", "nil json: trailing characters at line 1 (position 5)"),
        ("tru", "nil json: unexpected 't' at line 1 (position 1)"),
        ("-", "nil json: unexpected '-' at line 1 (position 1)"),
        ("[1,\n2,\nx]", "nil json: unexpected 'x' at line 3 (position 8)"),
        ("1e", "nil json: unexpected '1' at line 1 (position 1)"),
        ("[1-2]", "nil json: unexpected '1' at line 1 (position 2)"),
    ];
    for (text, want) in cases {
        // (an EVAL is one line: line breaks in the text go in as Lua escapes)
        let lua = text.replace('\r', r#"]==] .. "\r" .. [==["#).replace('\n', r#"]==] .. "\n" .. [==["#);
        let v = t.eval(&format!("return DEC([==[{lua}]==])"));
        t.check(v == *want, &format!("json.decode {text:?}"), |_| format!("json.decode {text:?}: {v}, want {want}"));
    }
    let v = t.eval("JSON.decode(5)");
    t.check(v.contains("json.decode needs a string, not number"), "json.decode of a number is an error", |_| {
        format!("decode(5): {v}")
    });
}
