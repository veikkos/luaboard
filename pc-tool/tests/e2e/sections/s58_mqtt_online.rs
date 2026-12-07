//! mqtt and the network: losing the Wi-Fi it connected over drops the
//! connection at once and it reconnects as soon as there is a way out; and
//! for an app on Lua API 3 the client keeps itself connected from the first
//! connection, so the app writes no retry code.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::fakes::mqtt::{self, Broker};
use crate::harness::{free_port, E2E_TIME, T};
use luaboard::tether::Relay;
use luaboard::{Device, Msg};

const MAIN_LUA: &str = r#"R = { closes = {} }
mqtt = require("mqtt")
function closed(e) R.closes[#R.closes + 1] = tostring(e) end
function up() R.ups = (R.ups or 0) + 1 print("up " .. R.ups) end
function loop() end
"#;

/// Install and run an app declaring `api` (none: no lua_api).
fn start(t: &mut T, name: &str, api: Option<u32>) {
    let json = match api {
        Some(v) => format!(r#"{{ "title": "M", "lua_api": {v} }}"#),
        None => r#"{ "title": "M" }"#.to_string(),
    };
    t.write(&format!("{name}/main.lua"), MAIN_LUA);
    t.write(&format!("{name}/app.json"), json);
    t.e(&["install", &t.path(name)]);
    t.e(&["run", name]);
}

/// A broker that holds each CONNECT's answer until `release`, then answers
/// `code`; `entered` counts the CONNECTs it holds.
fn held_broker(code: u8) -> (Broker, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let (entered, release) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let (entered2, release2) = (entered.clone(), release.clone());
    let gate = move |_: &str, _: &str, _: &str| {
        entered2.fetch_add(1, Ordering::SeqCst);
        let end = Instant::now() + Duration::from_secs(5);
        while !release2.load(Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(1));
        }
        code
    };
    (Broker::start(mqtt::Opts { auth: Some(Arc::new(gate)), ..Default::default() }), entered, release)
}

/// One turn of the relay; what the app prints comes with it, into `said`.
fn pump(relay: &mut Relay, dev: &mut Device, said: &mut String) {
    for m in relay.pump(dev, Duration::from_millis(2)).unwrap_or_default() {
        if let Msg::Log(l) = m {
            said.push_str(&l);
            said.push('\n');
        }
    }
}

/// The broker's CONNECTs from this client id.
fn connects(b: &Broker, id: &str) -> usize {
    b.log.lines().iter().filter(|l| l.starts_with(&format!("CONNECT {id}"))).count()
}

pub fn run(t: &mut T) {
    t.say("== mqtt follows the network; on Lua API 3 it keeps itself connected");
    t.wipe();
    t.boot_with(&["--set", "wifi_net=Simulator"]);
    t.wifi_up();

    start(t, "m1", None);
    let v1 = t.eval("return sys._app_lua_api()");
    let old = t.eval("do mqtt.connect('mqtt://127.0.0.1:1') end");
    start(t, "m3", Some(3));
    let v3 = t.eval("return sys._app_lua_api()");
    t.check(v1 == "1" && v3 == "3", "sys._app_lua_api is the app's", |_| format!("no lua_api: {v1}, lua_api 3: {v3}"));
    t.check(old.contains("must be called inside task()"), "API 1 and 2 keep today's first connect", |_| {
        format!("got: {old}")
    });

    // A broker that comes later is reached without app code.
    let port = free_port();
    t.eval(&format!("L = mqtt.connect('mqtt://127.0.0.1:{port}', {{ client_id = 'late' }})"));
    t.advance(3000);
    let why = t.eval("return tostring(L.error)");
    let late = Broker::start(mqtt::Opts { port, ..Default::default() });
    t.advance(5000); // (the next try, after its back-off)
                     // Connected as the app sees it too (the broker saw it before its answer
                     // reached the device): c.error is cleared with it.
    let ok = t.until_net(3.0, |t| connects(&late, "late") == 1 && t.eval("return L.connected") == "true");
    t.check(ok, "API 3: a broker that comes later is reached without app code", |t| {
        format!("connects {}, L.connected {}", connects(&late, "late"), t.eval("return L.connected"))
    });
    let after = t.eval("return tostring(L.error)");
    t.check(
        why.contains("refused") && after == "nil",
        "c.error says why it isn't connected yet, nil once it is",
        |_| format!("before: {why}, connected: {after}"),
    );
    t.eval("L:close()");

    // Offline: the client comes back at once, and connects when the network does.
    let b = Broker::start(mqtt::Opts::default());
    t.ctl(&["wifi=0", "advance=8000"]);
    let v = t.eval(&format!(
        "C = mqtt.connect('mqtt://127.0.0.1:{}', {{ client_id = 'm3', on_close = closed, on_connect = up }}) C:publish('m3/n', '1', {{ qos = 1 }}) \
         return tostring(C ~= nil) .. ' ' .. tostring(C.connected)",
        b.port
    ));
    t.ctl(&["wifi=1", "advance=16000"]); // (past Wi-Fi's back-off between tries)
    let ok = t.until_net(3.0, |_| b.log.grep("m3/n 1$"));
    t.check(
        v == "true false" && ok,
        "API 3: connect while offline returns the client, and it connects when the network is back",
        |_| format!("at connect: {v}, delivered: {ok}"),
    );

    t.ctl(&["wifi=0", "advance=8000"]);
    let v = t.eval("return tostring(C.connected) .. ' ' .. table.concat(R.closes, ',')");
    t.check(v == "false network lost", "offline drops the connection at once", |_| format!("connected, closes: {v}"));
    t.ctl(&["wifi=1", "advance=16000"]);
    let ok = t.until_net(3.0, |_| connects(&b, "m3") == 2);
    t.check(ok, "and it reconnects when the network is back", |_| format!("connects: {}", connects(&b, "m3")));

    // A refusal is final.
    let tries = Arc::new(AtomicUsize::new(0));
    let counted = tries.clone();
    let auth = move |_: &str, _: &str, _: &str| {
        counted.fetch_add(1, Ordering::SeqCst);
        4
    };
    let strict = Broker::start(mqtt::Opts { auth: Some(Arc::new(auth)), ..Default::default() });
    t.eval(&format!("D = mqtt.connect('mqtt://127.0.0.1:{}', {{ client_id = 'bad' }})", strict.port));
    let ok = t.until_net(3.0, |t| t.eval("return D.refused ~= nil") == "true");
    t.advance(10000);
    let (refused, n) = (t.eval("return D.refused"), tries.load(Ordering::SeqCst));
    t.check(ok && refused.contains("broker refused") && n == 1, "API 3: a refusal is final", |_| {
        format!("refused: {refused}, CONNECTs: {n}")
    });

    // "Server unavailable" is the broker's passing state: tried again.
    let tries = Arc::new(AtomicUsize::new(0));
    let counted = tries.clone();
    let busy = move |_: &str, _: &str, _: &str| if counted.fetch_add(1, Ordering::SeqCst) == 0 { 3 } else { 0 };
    let busy = Broker::start(mqtt::Opts { auth: Some(Arc::new(busy)), ..Default::default() });
    t.eval(&format!("U = mqtt.connect('mqtt://127.0.0.1:{}', {{ client_id = 'busy' }})", busy.port));
    t.until_net(3.0, |_| tries.load(Ordering::SeqCst) == 1);
    t.advance(2000); // (its back-off)
    let ok = t.until_net(3.0, |t| t.eval("return U.connected") == "true");
    let refused = t.eval("return tostring(U.refused)");
    t.check(ok && refused == "nil", "API 3: server unavailable is tried again, not final", |_| {
        format!("connected: {ok}, refused: {refused}, CONNECTs: {}", tries.load(Ordering::SeqCst))
    });
    t.eval("U:close()");

    // close() while the first connection is still being made: nothing comes of it.
    let (held, entered, release) = held_broker(0);
    t.server_silent(true);
    t.eval(&format!(
        "G = mqtt.connect('mqtt://127.0.0.1:{}', {{ client_id = 'gate', timeout = 60000, \
         on_connect = function() R.gate = 'connected' end }})",
        held.port
    ));
    t.until_net(3.0, |_| entered.load(Ordering::SeqCst) == 1); // (its CONNACK held back)
    t.eval("G:close()");
    release.store(true, Ordering::SeqCst);
    let closed = t.until_net(3.0, |_| held.log.has("CLOSE gate"));
    t.server_silent(false);
    t.advance(1000);
    let v = t.eval("return tostring(G.connected) .. ' ' .. tostring(R.gate)");
    t.check(closed && v == "false nil", "close() during the first connection: it doesn't connect after all", |_| {
        format!("connection closed: {closed}, connected/on_connect: {v}")
    });
    // ... and a refusal that comes after close() is no news to the app.
    let (held, entered, release) = held_broker(5);
    t.server_silent(true);
    let n0 = t.eval("return #R.closes");
    t.eval(&format!(
        "G = mqtt.connect('mqtt://127.0.0.1:{}', {{ client_id = 'gate5', timeout = 60000, on_close = closed }})",
        held.port
    ));
    t.until_net(3.0, |_| entered.load(Ordering::SeqCst) == 1);
    t.eval("G:close()");
    release.store(true, Ordering::SeqCst);
    t.until_net(3.0, |_| held.log.has("CLOSE gate5"));
    t.server_silent(false);
    t.advance(1000);
    let v = t.eval(&format!("return tostring(G.refused) .. ' ' .. (#R.closes - {n0})"));
    t.check(v == "nil 0", "close() during a refused first connection: no refusal, no on_close", |_| {
        format!("refused, on_close calls: {v}")
    });

    // Wi-Fi lost with the tether on: it drops and reconnects through the computer.
    let mut dev = t.dev();
    let mut relay = Relay::new(true); // (the broker is on this computer)
    relay.now = || E2E_TIME;
    // TUN ON at every pump: the device's clock runs ahead of ours here, and
    // the relay's every 2 s of ours would let the tether end (5 s of its).
    relay.keep_every = Duration::ZERO;
    // What the app prints (each connection up: "up N") comes with the pumps.
    let mut said = String::new();
    let _ = relay.pump(&mut dev, Duration::ZERO); // (the tether on)
    t.ctl(&["wifi=0"]);
    for _ in 0..12 {
        t.advance(1000);
        pump(&mut relay, &mut dev, &mut said);
    }
    // The third connection is up when the app has its CONNACK, which comes
    // through the relay too: not yet when the broker has the CONNECT.
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end && !(connects(&b, "m3") == 3 && said.contains("up 3\n")) {
        pump(&mut relay, &mut dev, &mut said);
    }
    let n = connects(&b, "m3");
    // Wi-Fi back while connected over the tether: that connection is fine, kept.
    t.ctl(&["wifi=1"]);
    for _ in 0..20 {
        t.advance(1000);
        pump(&mut relay, &mut dev, &mut said);
    }
    let kept = connects(&b, "m3");
    let _ = relay.stop(&mut dev);
    drop(dev);
    let closes = t.eval("return table.concat(R.closes, ',')"); // (the relay's stop then ends it, a moment later)
    t.check(
        n == 3 && closes.starts_with("network lost,network lost"),
        "Wi-Fi lost with the tether on: reconnects over the tether",
        |_| format!("connects {n}, closes: {closes}"),
    );
    t.check(
        kept == 3 && closes.matches("network lost").count() == 2,
        "Wi-Fi joining keeps a connection over the tether",
        |_| format!("connects {kept}, closes: {closes}"),
    );
    t.stop();

    // No Wi-Fi set up, tries failing on a long back-off: the tether coming
    // is the network coming back, and it tries at once.
    t.wipe();
    t.boot();
    start(t, "m5", Some(3));
    let port = free_port();
    t.eval(&format!("T = mqtt.connect('mqtt://127.0.0.1:{port}', {{ client_id = 'tet' }})"));
    for _ in 0..16 {
        t.advance(1000); // (tries at 0, 1, 3, 7 and 15 s: the next at 31)
        std::thread::sleep(Duration::from_millis(5));
    }
    let b = Broker::start(mqtt::Opts { port, ..Default::default() });
    let mut dev = t.dev();
    let mut relay = Relay::new(true);
    relay.now = || E2E_TIME;
    relay.keep_every = Duration::ZERO;
    let _ = relay.pump(&mut dev, Duration::ZERO);
    let end = Instant::now() + Duration::from_secs(3);
    let mut steps = 0;
    while Instant::now() < end && connects(&b, "tet") == 0 {
        if steps < 3 {
            t.advance(300); // (under a second of the device's time in all)
            steps += 1;
        }
        let _ = relay.pump(&mut dev, Duration::from_millis(2));
    }
    let n = connects(&b, "tet");
    let _ = relay.stop(&mut dev);
    drop(dev);
    t.check(n == 1, "the tether coming ends the back-off: it connects at once", |_| format!("connects: {n}"));
    t.stop();
}
