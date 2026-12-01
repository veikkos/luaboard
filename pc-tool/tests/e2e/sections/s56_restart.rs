//! `luaboard restart`: the device stops its app (its store written, as at
//! any stop) and restarts, as after power-on: into the autostart app.

use crate::harness::T;

/// Counts its starts in its store.
const APP: &str = r#"N = (store.get("n") or 0) + 1
store.set("n", N)
function loop() end
"#;

pub fn run(t: &mut T) {
    t.say("== restart");
    t.wipe();
    t.boot();
    t.write("counter/main.lua", APP);
    t.write("counter/app.json", r#"{ "title": "Counter", "version": "1.0", "lua_api": 1 }"#);
    t.e(&["install", &t.path("counter")]);
    t.e(&["autorun", "counter"]);
    t.e(&["run", "counter"]);
    t.wait_lua(3.0, "N == 1");

    let out = t.e(&["restart"]);
    let back = t.until(5.0, |t| t.info("reset") == "sw" && t.info("running") == "counter/main.lua");
    t.check(out.contains("restarting") && back, "it restarts, into the autostart app", |t| {
        format!("restart: {out} / reset {}, running {}", t.info("reset"), t.info("running"))
    });
    let n = t.eval("N");
    t.check(n == "2", "the app's store was written before the restart", |_| format!("N after the restart: {n}"));
    t.stop();
}
