//! Whether the device is online and how (net.online), being told when that
//! changes (net.on) and waiting for it in a task (net.wait_online): over
//! Wi-Fi, the USB tether, both and neither.

use std::net::TcpListener;

use crate::harness::{E2E_TIME, T};

/// Records each event with what net.online() said inside its handler.
const EVENTS_LUA: &str = r#"R = { ev = {} }
local function note(s)
  local on, via = net.online()
  R.ev[#R.ev + 1] = s .. "(" .. tostring(on) .. " " .. tostring(via) .. ")"
end
net.on("online", function(via) note("online:" .. via) end)
net.on("offline", function() note("offline") end)
function W(ms)
  R.w = nil
  task(function() local a, b = net.wait_online(ms) R.w = tostring(a) .. " " .. tostring(b) end)
end
function loop() end
"#;

fn events(t: &T) -> String {
    t.eval("return table.concat(R.ev, ',')")
}

/// The AP away or back (`wifi=0` / `wifi=1`), and the device's time for
/// Wi-Fi to notice, 1 s at a time while the computer keeps the tether on (it
/// ends after 5 s of the device's time without a line). Done once
/// net.online() says `via`, or after 20 s.
fn ap_keeping_tether(t: &mut T, ctl: &str, via: &str) {
    t.ctl(&[ctl]);
    for _ in 0..20 {
        t.advance(1000);
        let _ = t.dev().ping(&mut |_| {});
        if t.eval("return tostring(select(2, net.online()))") == via {
            break;
        }
    }
}

pub fn run(t: &mut T) {
    t.say("== net.online, net.on, net.wait_online");
    t.wipe();
    t.boot_with(&["--set", "wifi_net=Simulator"]);
    t.wifi_up();

    let v = t.eval("return tostring(net.online()) .. ' ' .. tostring(select(2, net.online()))");
    t.check(v == "true wifi", "net.online(): true, wifi on Wi-Fi", |_| format!("net.online(): {v}"));

    t.write("ev.lua", EVENTS_LUA);
    t.e(&["put", &t.path("ev.lua"), "--app", "ev", "--run", "ev.lua"]);
    t.advance(200);
    let v = events(t);
    t.check(v.is_empty(), "no event for the state at start", |_| format!("events: {v}"));

    t.eval("R.t = nil task(function() local t0 = sys.millis() net.wait_online() R.t = sys.millis() - t0 end)");
    t.advance(100);
    let v = t.eval("return R.t");
    t.check(v == "0", "wait_online while online returns at once", |_| format!("waited {v} ms"));

    let v = t.eval("do net.on('up', print) end");
    t.check(
        v.contains(r#"eval:1: net.on: event is "online" or "offline""#),
        "a bad event name points at the app's line",
        |_| format!("got: {v}"),
    );

    // The tether while on Wi-Fi: Wi-Fi stays the way out, no event.
    let _ = t.dev().tun_on(E2E_TIME + 1000, &mut |_| {});
    t.advance(200);
    let v = events(t);
    t.check(v.is_empty(), "the tether while on Wi-Fi: no event", |_| format!("events: {v}"));
    ap_keeping_tether(t, "wifi=0", "tether");
    let v = events(t);
    t.check(v == "online:tether(true tether)", "Wi-Fi lost with the tether on: online(tether), not offline", |_| {
        format!("events: {v}")
    });
    let _ = t.dev().tun_off(&mut |_| {});
    t.advance(100);
    let _ = t.dev().tun_on(E2E_TIME + 2000, &mut |_| {});
    t.advance(100);
    ap_keeping_tether(t, "wifi=1", "wifi");
    let _ = t.dev().tun_off(&mut |_| {});
    t.advance(100);
    let v = events(t);
    let want = "online:tether(true tether),offline(false nil),online:tether(true tether),online:wifi(true wifi)";
    t.check(
        v == want,
        "tether off: offline; on: online(tether); Wi-Fi joins: online(wifi); tether off on Wi-Fi: nothing",
        |_| format!("events: {v}"),
    );

    t.eval("R.ev = {}");
    t.ctl(&["wifi=0", "advance=8000"]);
    let v = events(t);
    t.check(v == "offline(false nil)", "offline event when the AP goes", |_| format!("events: {v}"));

    let v = t.eval("return select(2, net.wait_online())");
    t.check(v == "wait_online() needs task()", "wait_online outside a task, offline", |_| format!("got: {v}"));

    t.eval("W(500)");
    t.advance(1000);
    let v = t.eval("return R.w");
    t.check(v == "nil timeout", "wait_online times out", |_| format!("got: {v}"));

    // An app's connection opened while Wi-Fi rejoins waits for it.
    let server = TcpListener::bind("127.0.0.1:0").unwrap(); // (never accepts: the backlog does)
    let port = server.local_addr().unwrap().port();
    t.eval(&format!(
        "function C(ms, opts) R.c = nil S = net.connect('127.0.0.1', {port}, opts) \
         task(function() local ok, err = S:wait_connected(ms) R.c = tostring(ok) .. ' ' .. tostring(err) end) end"
    ));
    t.eval("C(500)");
    t.advance(1000);
    let v = t.eval("return R.c");
    t.check(v.ends_with(": no network"), "a connection waiting for Wi-Fi runs out of time as no network", |_| {
        format!("got: {v}")
    });

    t.eval("W() C(30000)");
    t.advance(500);
    let waiting = t.eval("return S:status()");
    // Wi-Fi back (past its back-off between tries): wait_online wakes, and
    // the connection's answer comes a pass or more after.
    t.ctl(&["wifi=1", "advance=16000"]);
    let ok = t.until_sim(2.0, |t| t.eval("return R.w") == "true wifi" && t.eval("return R.c") != "nil");
    let v = events(t);
    t.check(ok && v.ends_with("online:wifi(true wifi)"), "wait_online wakes when the AP is back", |t| {
        format!("R.w {}, events {v}", t.eval("return R.w"))
    });
    let c = t.eval("return R.c");
    t.check(
        waiting == "connecting" && c == "true nil",
        "a connection opened while Wi-Fi rejoins waits and connects",
        |_| format!("while away: {waiting}, then: {c}"),
    );

    t.server_silent(true);
    t.eval("C(300, { tls = true })"); // (connected, but the TLS handshake gets no answer)
    t.advance(1000);
    t.server_silent(false);
    let v = t.eval("return R.c");
    t.check(v.ends_with(": timeout"), "online and unanswered still says timeout", |_| format!("got: {v}"));

    // A connection over Wi-Fi ends with it, though Wi-Fi is soon back (the
    // server never saw it go, and the socket would wait on it for ever).
    t.eval("C(1000)");
    t.advance(200);
    let before = t.eval("return R.c");
    t.ctl(&["wifi=0", "advance=8000"]);
    t.ctl(&["wifi=1", "advance=16000"]);
    t.until_sim(2.0, |t| t.eval("return tostring(net.online())") == "true");
    let v = t.eval(
        "local st, why = S:status() local d, e = S:recv() \
         return st .. ' ' .. tostring(why) .. ', ' .. tostring(d) .. ' ' .. tostring(e)",
    );
    let want = "closed network lost, nil network lost";
    t.check(before == "true nil" && v == want, "losing Wi-Fi ends the connections over it", |_| {
        format!("connected: {before}, after the loss: {v}")
    });
    drop(server);

    // A script with only a net handler keeps running, and gets nothing from
    // the last script's handlers.
    t.write("nh.lua", "net.on('offline', function() end)\n");
    t.e(&["put", &t.path("nh.lua"), "--app", "nh", "--run", "nh.lua"]);
    t.advance(500);
    let running = t.info("running");
    t.check(running.starts_with("nh"), "a script with only a net handler keeps running", |_| {
        format!("running: {running}")
    });
    t.ctl(&["wifi=0", "advance=8000"]);
    let (gone, running) = (t.eval("return R == nil"), t.info("running"));
    t.check(
        gone == "true" && running.starts_with("nh"),
        "the next script gets no events from the last one's handlers",
        |_| format!("R gone: {gone}, running: {running}"),
    );
    t.stop();
}
