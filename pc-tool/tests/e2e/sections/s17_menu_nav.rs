//! Apps, the home menu, the buttons and touch events, Settings.

use crate::harness::ui::{self, row, LAST, ROW_H, SETTINGS};
use crate::harness::{grep, T};

/// The menu's header has a light-blue line along its bottom edge (y = 28).
const MENU_PX: &str = "local c = disp.get(100, 28) return (c >> 16) < 120 and (c & 255) > 200";

/// Lua: is the pixel at the left edge of the row at y gray (pressed)?
fn gray(y: i32) -> String {
    format!(
        "local c = disp.get(6, {y}) local r, g, b = c >> 16, (c >> 8) & 255, c & 255 \
         return r > 70 and g > 80 and b > 95 and b < 130"
    )
}

// touch.on(): the system tells a press from a long press, one event per touch
const EV_LUA: &str = r#"ev = {}
for _, k in ipairs({ "press", "long", "tap", "hold", "swipe" }) do
  touch.on(k, function(a, b, c)
    ev[#ev + 1] = k .. ":" .. tostring(a) .. (b and "," .. b or "") .. (c and "," .. c or "")
    down = touch.button()           -- the button still held when the event came
  end)
end
function evs() return table.concat(ev, " ") end
"#;

/// The "running:" line of `info` (what `E info | grep running` shows).
fn running(t: &T) -> String {
    t.e(&["info"]).lines().filter(|l| l.contains("running")).collect::<Vec<_>>().join("\n")
}

/// A finger from (x0, y) to (x1, y), let go there: a drag, and a swipe to the right.
fn swipe_right(t: &mut T, x0: i32, y: i32, x1: i32) {
    let mid = (x0 + x1) / 2;
    t.ctl(&[
        &format!("touch={x0},{y}"),
        "advance=50",
        &format!("touch={mid},{y}"),
        "advance=50",
        &format!("touch={x1},{y}"),
        "advance=50",
        "touch=-",
        "advance=250",
    ]);
}

fn hold_at(t: &mut T, x: i32, y: i32) {
    t.ctl(&[&format!("touch={x},{y}"), "advance=1000", "touch=-", "advance=250"]);
}

/// The list rows (of the first n on the screen) drawn selected, in a screenshot taken now.
fn selected_rows(t: &mut T, name: &str, n: i32) -> Vec<i32> {
    let shot = t.shot(name);
    (0..n)
        .filter(|&i| shot.count(6..7, row(i) as usize..row(i) as usize + 1, |r, _, b| r < 60 && b > 120) == 1)
        .collect()
}

/// Settings: drag the list to its end and tap Back (the last row).
fn settings_back(t: &mut T) {
    // Two drags up: past the end however many rows Settings has, Back last.
    for _ in 0..2 {
        t.ctl(&[
            &format!("touch=60,{LAST}"),
            "advance=50",
            "touch=60,105",
            "advance=50",
            "touch=60,15",
            "advance=50",
            "touch=-",
            "advance=250",
        ]);
    }
    t.tap_at(60, LAST);
}

/// The screen's state from `info`: "on" or "off".
fn screen(t: &T) -> String {
    let info = t.e(&["info"]);
    info.lines().find_map(|l| l.trim().strip_prefix("screen:")).unwrap_or("").trim().to_string()
}

fn percent(s: &str) -> Option<i64> {
    s.trim().parse().ok()
}

pub fn run(t: &mut T) {
    t.say("== apps, home menu, buttons, settings");
    t.wipe();
    t.boot();
    let ok = t.wait_lua(2.0, MENU_PX);
    t.check(ok, "boots into the home menu", |_| "no menu at boot".into());
    let paint = t.root.join("marketplace/paint").to_string_lossy().into_owned();
    let hello = t.root.join("marketplace/hello/main.lua").to_string_lossy().into_owned();
    let ok = t.e(&["install", &paint]).contains("INSTALLED paint");
    t.check(ok, "install a project folder", |_| "install folder".into());
    let ok = t.work.join("nvs.bin.flash/paint/main.lua").is_file();
    t.check(ok, "installed app is a file in the simulator's flash folder", |_| "not in the flash folder".into());
    let ok = t.work.join("nvs.bin.flash/paint/app.json").is_file();
    t.check(ok, "install takes the project's app.json along", |_| "no app.json installed".into());
    t.e(&["put", &hello]);
    let apps = t.e(&["apps"]);
    let ok = grep("^paint .*installed", &apps) && grep("^hello .*RAM only", &apps);
    t.check(ok, "apps: installed vs. RAM only", |_| format!("apps: {apps}"));
    // The focus (the selected row shown as such) is the buttons': none until one is used,
    // and the press that brings it does nothing else.
    let none = selected_rows(t, "boot.ppm", ui::HOME_ROWS);
    t.press("B");
    let first = selected_rows(t, "focus.ppm", ui::HOME_ROWS);
    let ok = none.is_empty() && first == [0] && t.e(&["info"]).contains("running: -");
    t.check(ok, "no row shows selected until a button is pressed; that press only shows the focus", |t| {
        format!("selected rows at boot {none:?}, after B {first:?}, {}", running(t))
    });
    t.press("B"); // first row: hello
    let ok = t.until(3.0, |t| t.e(&["info"]).contains("running: hello/main.lua"));
    t.check(ok, "B opens the selected app", |t| format!("B didn't open: {}", running(t)));
    t.press_for("B", 1000); // hold B
    let ok = t.e(&["info"]).contains("running: -") && t.eval(MENU_PX) == "true";
    t.check(ok, "holding B goes back to the menu", |t| format!("long B: {}", running(t)));
    t.press("C"); // down to paint, open
    t.press("B");
    let ok = t.e(&["info"]).contains("running: paint/main.lua");
    t.check(ok, "C moves down the list", |t| format!("C: {}", running(t)));
    t.press("B");
    let ok = t.e(&["info"]).contains("running: paint/main.lua");
    t.check(ok, "a short B goes to the app, not the menu", |_| "short B left the app".into());
    t.eval("sys.exit()");
    let ok = t.until(2.0, |t| t.e(&["info"]).contains("running: -") && t.eval(MENU_PX) == "true");
    t.check(ok, "sys.exit() returns to the menu", |_| "sys.exit".into());
    t.write("ev.lua", EV_LUA);
    t.ctl(&["button=A", "advance=100"]); // held in the menu while the app starts
    t.e(&["put", &t.path("ev.lua"), "--app", "ev", "--run", "ev.lua"]);
    t.ctl(&["advance=1000", "button=-", "advance=200"]);
    let v = t.eval("evs()");
    t.check(v.is_empty(), "a touch from the menu isn't the new app's", |_| format!("focus: {v}"));
    // No EVAL while B is held: the chip's clock also runs in real time, and on a
    // slow machine the CLI call alone could make it 800 ms, the back gesture.
    t.ctl(&["button=B", "advance=200", "button=-", "advance=200"]);
    let v = t.eval("evs(), tostring(down)");
    t.check(v == "press:B\tnil", "a short press arrives when it's let go, not while held", |_| format!("press B: {v}"));
    t.eval("ev = {}");
    t.ctl(&["button=A", "advance=1000", "button=-", "advance=200"]);
    let v = t.eval("evs()");
    t.check(v == "long:A", "a long press is only a long press (no press after it)", |_| format!("long A: {v}"));
    t.eval("ev = {}");
    t.tap_at(50, 60);
    t.ctl(&["touch=200,100", "advance=1000", "touch=-", "advance=200"]);
    t.ctl(&[
        "touch=160,180",
        "advance=50",
        "touch=160,140",
        "advance=50",
        "touch=160,100",
        "advance=50",
        "touch=-",
        "advance=200",
    ]);
    let v = t.eval("evs()");
    t.check(v == "tap:50,60 hold:200,100 swipe:up,160,180", "screen: tap, hold and swipe", |_| {
        format!("screen events: {v}")
    });
    // A, not B: held past 800 ms (real time counts too) A is only a long press.
    let idle = t.eval("touch.button()");
    t.ctl(&["button=A", "advance=100"]);
    let held = t.eval("touch.button()");
    t.ctl(&["button=-", "advance=100"]);
    t.check(idle == "nil" && held == "A", "touch.button(): the button held right now", |_| {
        format!("touch.button: {idle} {held}")
    });
    // Each frame: what touch.button() says, after the frame's events ("P": a
    // press). The button stays held until the frame its press comes, never a
    // frame with neither (a lit button blinked off before its press lit it).
    t.eval(
        r#"sys.rate(50); seen = {}; touch.on("press", function() seen[#seen + 1] = "P" end)
        function loop() seen[#seen + 1] = touch.button() or "-" end"#,
    );
    t.ctl(&["advance=100", "button=A", "advance=200", "button=-", "advance=200"]);
    let seen = t.eval("loop = nil; sys.rate(30); return table.concat(seen)");
    t.check(grep("^-+A+P-+$", &seen), "touch.button() holds until the frame of its press", |_| {
        format!("frames: {seen}")
    });
    t.eval(r#"touch.on("press", function(a) ev[#ev + 1] = "press:" .. a; down = touch.button() end)"#);
    t.eval("ev = {}");
    t.ctl(&["touch=40,236", "advance=50", "touch=40,245", "advance=50", "touch=-", "advance=200"]);
    let v = t.eval("evs()");
    t.check(v == "tap:40,236", "a touch that drifts onto the strip is still one tap", |_| format!("drift: {v}"));
    t.eval("ev = {}");
    t.ctl(&["touch=100,100", "advance=50", "touch=110,108", "advance=50", "touch=-", "advance=200"]);
    let v = t.eval("evs()");
    t.check(v == "tap:100,100", "a tap that rolls a little is still a tap", |_| format!("sloppy tap: {v}"));
    t.eval("ev = {}");
    t.ctl(&["touch=150,242", "advance=50", "touch=150,275", "advance=50", "touch=-", "advance=200"]);
    let v = t.eval("evs()");
    t.check(v == "press:B", "a press that rolls on its button is still a press", |_| format!("roll on B: {v}"));
    t.eval(
        r#"ev = {}; touch.on("drag", function(x, y, x0, y0, ended) ev[#ev + 1] = "drag:" .. x .. "," .. y .. (ended and ",end" or "") end)"#,
    );
    t.ctl(&[
        "touch=100,100",
        "advance=50",
        "touch=100,120",
        "advance=50",
        "touch=100,104",
        "advance=50",
        "touch=-",
        "advance=200",
    ]);
    let v = t.eval("evs()");
    t.check(
        v == "drag:100,120 drag:100,104 drag:100,104,end",
        "a drag is never a tap, even let go where it started",
        |_| format!("drag back: {v}"),
    );
    t.eval("ev = {}");
    t.ctl(&["touch=100,100", "advance=50", "touch=120,100", "advance=50", "touch=-", "advance=200"]);
    let v = t.eval("evs()");
    t.check(
        v == "drag:120,100 drag:120,100,end swipe:right,100,100",
        "a drag let go away from its start is also a swipe",
        |_| format!("drag swipe: {v}"),
    );
    t.eval(r#"ev = {}; touch.on("drag", nil); touch.on("long", nil); touch.on("hold", nil)"#);
    t.ctl(&["button=C", "advance=1000", "button=-", "advance=200"]);
    t.ctl(&["touch=80,90", "advance=1000", "touch=-", "advance=250"]);
    let v = t.eval("evs()");
    t.check(v.is_empty(), "a long press or hold without its handler is nothing (no press, no tap)", |_| {
        format!("no fallback: {v}")
    });
    // A slow app: a frame takes 0.9 s. Two of them, then it's quick again (a
    // command from the PC waits for the frame to end, in real time).
    t.eval("ev = {}; local n = 0; function loop() sys.delay(900) n = n + 1 if n == 2 then loop = nil end end");
    t.ctl(&[
        "advance=100",
        "touch=60,60",
        "advance=60",
        "touch=-",
        "advance=80",
        "touch=60,60",
        "advance=60",
        "touch=-",
        "advance=1700",
    ]);
    let v = t.eval("evs()");
    t.check(v == "tap:60,60 tap:60,60", "two quick taps during one slow frame are two taps", |_| {
        format!("slow frame: {v}")
    });
    t.eval("loop = nil");
    t.ctl(&["advance=1000"]);
    let pid = t.e_bg(
        "wait.out",
        &[
            "--linger",
            "0",
            "eval",
            "print('waiting') local t0 = sys.millis() repeat sys.delay(20) until touch.read() or sys.millis() - t0 > 60000 return touch.read()",
        ],
    );
    // The call is under way (looked for in real time: an until's steps would
    // move the device's clock on, through the wait).
    t.until_real(10.0, |t| t.read("wait.out").contains("waiting"));
    t.ctl(&["touch=70,80", "advance=200"]);
    t.wait_bg(pid, 60.0);
    t.ctl(&["touch=-", "advance=300"]);
    let out = t.read("wait.out");
    t.check(grep("70.*80", &out), "a script can wait for a finger inside one call", |_| {
        format!("wait for touch: {out}")
    });
    t.eval("ev = {}");
    t.eval("ev = {}");
    t.ctl(&["touch=165,260", "advance=50", "touch=100,260", "advance=50", "touch=-", "advance=200"]);
    let v = t.eval("evs()");
    t.check(v.is_empty(), "a press slid off its button is cancelled", |_| format!("slide off: {v}"));
    t.ctl(&["button=B", "advance=600"]);
    let v = t.eval("evs()");
    t.check(v.is_empty(), "a held B isn't the app's", |_| format!("held B: {v}"));
    t.ctl(&["advance=400", "button=-", "advance=300"]);
    let ok = t.e(&["info"]).contains("running: -");
    t.check(ok, "holding B leaves the app", |t| format!("hold B: {}", running(t)));
    t.e(&["uninstall", "ev"]);

    // the menu by touch only: hold an app for its options, the error screen
    t.wait_lua(2.0, MENU_PX);
    t.ctl(&[&format!("touch=60,{}", row(0)), "advance=100"]);
    let ok = t.eval(&gray(row(0))) == "true";
    t.check(ok, "a row shows pressed (gray) under the finger", |t| format!("pressed: {}", t.eval("disp.get(6, 40)")));
    t.ctl(&[&format!("touch=60,{}", row(1)), "advance=100"]); // slid: no longer a tap, not pressed
    let ok = t.eval(&gray(row(0))) == "false";
    t.check(ok, "... not once the finger slides", |_| "pressed after slide".into());
    t.ctl(&["touch=-", "advance=250"]);
    t.ctl(&[&format!("touch=60,{SETTINGS}"), "advance=1000"]); // hold Settings (nothing to do on a hold) ...
    let ok = t.eval(&gray(SETTINGS)) == "true";
    t.check(ok, "a held row stays pressed", |t| format!("held row: {}", t.eval(&format!("disp.get(6, {SETTINGS})"))));
    t.ctl(&["touch=-", "advance=250"]); // ... and let go: it opens, like a tap
    t.tap_at(256, row(0)); // in Settings: the bar (at home this would open hello)
    let ok = t.eval("disp.brightness()") == "100" && t.e(&["info"]).contains("running: -");
    t.check(ok, "letting go of a held row acts like a tap", |t| {
        format!("hold-up: {} {}", t.eval("disp.brightness()"), running(t))
    });
    t.tap_at(239, row(0)); // brightness back to 80, Back
    settings_back(t);
    hold_at(t, 60, row(0)); // first row: hello -> its options
    t.tap_at(60, row(2)); // options of a RAM app: Open, Clear data, Uninstall, Back
    let v = t.eval(&format!("local c = disp.get(6, {}) return (c >> 16) > 120 and ((c >> 8) & 255) < 60", row(2)));
    t.check(v == "true", "a row waiting for its confirm shows red without the focus too", |t| {
        format!("Uninstall tapped once: {}", t.eval(&format!("disp.get(6, {})", row(2))))
    });
    t.tap_at(60, row(3));
    let touched = selected_rows(t, "touched.ppm", ui::HOME_ROWS);
    t.press("C"); // home again. A button after the finger: the focus is back, on hello
    let back = selected_rows(t, "focus_back.ppm", ui::HOME_ROWS);
    t.check(
        touched.is_empty() && back == [0],
        "a finger on the screen hides the focus, a button brings it back",
        |_| format!("selected rows after the taps {touched:?}, after C {back:?}"),
    );
    t.press("C"); // C moves to paint, B opens it
    t.press("B");
    let ok = t.e(&["info"]).contains("running: paint/main.lua");
    t.check(ok, "holding an app opens its options; Back by touch", |t| format!("hold app: {}", running(t)));
    // How an app is left decides the focus too: none after the power key, though B opened the app ...
    t.ctl(&["power=short", "advance=300"]);
    t.until(2.0, |t| t.e(&["info"]).contains("running: -"));
    let power = selected_rows(t, "left_power.ppm", ui::HOME_ROWS);
    t.tap_at(60, row(1)); // ... and on the app after B held, though a tap opened it
    t.until(2.0, |t| t.e(&["info"]).contains("running: paint/main.lua"));
    t.press_for("B", 1000);
    t.until(2.0, |t| t.e(&["info"]).contains("running: -"));
    let held = selected_rows(t, "left_b.ppm", ui::HOME_ROWS);
    t.check(
        power.is_empty() && held == [1],
        "leaving an app: no focus after the power key, the focus after B held",
        |_| format!("selected rows after the power key {power:?}, after B held {held:?}"),
    );
    t.write("boom.lua", "error(\"boom\")\n");
    t.e(&["put", &t.path("boom.lua"), "--app", "boom", "--run", "boom.lua"]);
    hold_at(t, 160, 120);
    let ok = t.until_sim(2.0, |t| t.eval(MENU_PX) == "true" && t.e(&["info"]).contains("running: -"));
    t.check(ok, "holding the error screen goes back to the menu", |_| "error screen hold".into());
    t.e(&["uninstall", "boom"]);
    t.tap_at(60, SETTINGS); // tap Settings (bottom row)
    t.press("B"); // the focus, on Brightness
    t.press("B"); // edit, 80 -> 60, save
    t.press("A");
    t.press("A");
    t.press("B");
    let v = t.eval("disp.brightness()");
    t.check(v == "60", "brightness set in Settings", |_| format!("brightness: {v}"));
    t.tap_at(256, row(0)); // touch: the bar's right end
    let v = t.eval("disp.brightness()");
    t.check(v == "100", "tapping the brightness bar sets it", |_| format!("bar tap: {v}"));
    t.tap_at(210, row(0)); // half way along
    let b = t.eval("disp.brightness()");
    let ok = percent(&b).is_some_and(|n| (45..=60).contains(&n));
    t.check(ok, &format!("... to where it's tapped ({b}%)"), |_| format!("bar middle: {b}"));
    t.ctl(&[
        &format!("touch=180,{}", row(0)),
        "advance=50",
        &format!("touch=200,{}", row(0)),
        "advance=50",
        &format!("touch=240,{}", row(0)),
        "advance=50",
    ]);
    // (the bar is filled to 238 at 80 %, and was to 210)
    let v = t.eval(&format!("local c = disp.get(228, {}) return (c >> 16) < 120 and (c & 255) > 200", row(0)));
    t.check(v == "true", "the bar follows the finger along it", |t| {
        format!("the bar at 228 mid-drag: {}", t.eval(&format!("disp.get(228, {})", row(0))))
    });
    t.ctl(&["touch=-", "advance=250"]);
    let b = t.eval("disp.brightness()");
    let ok = percent(&b).is_some_and(|n| (75..=85).contains(&n));
    t.check(ok, &format!("dragging along the brightness bar sets it ({b}%)"), |_| format!("bar drag: {b}"));
    t.tap_at(290, row(0)); // the % label (like the name): selects the row only
    let v = t.eval("disp.brightness()");
    t.check(v == b, "the % label isn't part of the bar", |_| format!("label: {v}"));
    t.press("C"); // the focus, then down: not in the edit mode, where C would brighten
    t.press("C");
    let v = t.eval("disp.brightness()");
    t.check(v == b, "tapping Brightness doesn't start the button edit mode", |_| format!("edit mode: {v}"));
    t.tap_at(60, row(5)); // Autostart: the picker (Off, paint, Back)
    t.tap_at(60, row(1)); // second row: paint
    let v = t.e(&["autorun"]);
    t.check(v.contains("AUTORUN paint"), "autostart picked by touch", |_| format!("picker: {v}"));
    t.tap_at(60, row(5)); // the picker again, first row: off
    t.tap_at(60, row(0));
    let v = t.e(&["autorun"]);
    t.check(v.contains("AUTORUN off"), "autostart off by touch", |_| format!("picker off: {v}"));
    // the screen sleeps: after the Screen off time, by Sleep now, by a long press of the power key
    t.tap_at(60, row(2)); // Sleep after: never -> after 1 min
                          // (Half way: the clock runs on in real time between advances, so a check
                          // just before the minute could see it pass on a slow computer.)
    t.advance(30_000);
    let on = screen(t) == "on";
    t.advance(31_000);
    let ok = on && screen(t) == "off";
    t.check(ok, "the screen goes off after the Screen off time", |t| format!("screen off: {}", screen(t)));
    t.tap_at(60, row(2)); // wakes it; not a tap on Sleep after (that would change it)
    let ok = screen(t) == "on";
    t.check(ok, "a tap wakes the screen and does nothing else", |t| format!("wake tap: {}", screen(t)));
    t.write("keep.lua", "disp.keep_awake(true)\nfunction loop() end\n");
    t.e(&["put", &t.path("keep.lua"), "--app", "keep", "--run", "keep.lua"]);
    t.advance(61_000);
    let kept = screen(t) == "on";
    t.eval("disp.keep_awake(false)");
    t.advance(61_000);
    let ok = kept && screen(t) == "off";
    t.check(ok, "disp.keep_awake holds the screen on until let go", |t| format!("keep_awake: {}", screen(t)));
    t.tap_at(160, 120); // wake
    t.eval("disp.keep_awake(true)");
    t.e(&["stop"]);
    t.advance(61_000);
    let ok = screen(t) == "off";
    t.check(ok, "... and ends with the app", |t| format!("keep_awake after stop: {}", screen(t)));
    t.tap_at(160, 120); // wake (on the home menu: only that)
    t.e(&["uninstall", "keep"]);
    t.tap_at(60, SETTINGS); // Settings again
    for _ in 0..6 {
        t.tap_at(60, row(2)); // 2, 5, 15, 30, 60 min, never
    }
    t.advance(61_000);
    let ok = screen(t) == "on";
    t.check(ok, "Screen off back to never", |t| format!("never: {}", screen(t)));
    // Volume: the same bar as Brightness, right under it
    t.tap_at(256, row(1)); // the bar's right end
    let full = t.eval("sound.volume()");
    t.tap_at(162, row(1)); // its left end: off (brightness stops at 10 %)
    let off = t.eval("sound.volume()");
    t.press("B"); // with the buttons: the focus (on Volume, tapped last), edit, 0 -> 20, save
    t.press("B");
    t.press("C");
    t.press("C");
    t.press("B");
    let edited = t.eval("sound.volume()");
    let ok = full == "100" && off == "0" && edited == "20";
    t.check(ok, "Volume is a bar too: tap it, or B then A and C", |_| format!("volume: {full} {off} {edited}"));
    t.tap_at(60, row(4)); // Sleep now
    let off = screen(t) == "off";
    t.ctl(&["power=short", "advance=300"]); // wakes it, doesn't go home
    let ok = off && screen(t) == "on" && t.eval(MENU_PX) == "true";
    t.check(ok, "Sleep now; the power key wakes it", |t| format!("sleep now: {}", screen(t)));
    // A tap on Sleep now selects nothing: awake again its row isn't lit (selected or pressed),
    // and the focus comes back on the row selected before (Volume).
    let shot = t.shot("woke.ppm");
    let lit =
        (0..7).any(|i| shot.count(6..7, row(i) as usize..row(i) as usize + 1, |r, g, b| r.max(g).max(b) > 60) == 1);
    t.press("A");
    let selected = selected_rows(t, "woke_focus.ppm", 7);
    t.check(!lit && selected == [1], "... and Sleep now isn't left selected, or shown pressed", |_| {
        format!("a row lit after waking: {lit}, selected rows after a button: {selected:?}")
    });
    t.ctl(&["power=long", "advance=300"]);
    let off = screen(t) == "off";
    t.tap_at(160, 120);
    let ok = off && screen(t) == "on";
    t.check(ok, "a long press of the power key turns the screen off", |t| format!("long press: {}", screen(t)));
    settings_back(t);
    let ok = t.eval(MENU_PX) == "true";
    t.check(ok, "Settings' Back row by touch", |_| "settings back".into());
    // An edit with the buttons, and then a finger scrolls the list: the edit is given up.
    t.tap_at(60, SETTINGS);
    let was = t.eval("disp.brightness()");
    t.press("B"); // the focus, edit, one step down
    t.press("B");
    t.press("A");
    for k in 0..4 {
        t.ctl(&[&format!("touch=60,{}", row(5) - k * ROW_H), "advance=50"]);
    }
    t.ctl(&["touch=-", "advance=250"]);
    t.press("C"); // the buttons again: the focus (in its own colour, not the edit's), then down
    let focus = selected_rows(t, "edit_dragged.ppm", ui::ROWS);
    t.press("C");
    let now = t.eval("disp.brightness()");
    let ok = focus == [0] && now == was && !t.read("sim.err").contains("crash");
    t.check(ok, "scrolling the list gives up an edit made with the buttons", |_| {
        format!("brightness {was}, after the drag and C {now}, focus on rows {focus:?}")
    });
    settings_back(t);
    // With the buttons: down through every row to Back (the information rows are skipped)
    t.tap_at(60, SETTINGS); // Settings: the focus, then nine rows to change before Back
    for _ in 0..10 {
        t.press("C");
    }
    let ok = !t.read("sim.err").contains("crash") && t.e(&["info"]).contains("running: -");
    t.check(ok, "the buttons walk Settings down to Back", |t| format!("walk to Back: {}", t.read("sim.err")));
    t.press("B");
    let ok = t.eval(MENU_PX) == "true" && !t.read("sim.err").contains("crash");
    t.check(ok, "... and B there leaves Settings", |_| "B on Back".into());
    // A swipe to the right goes back, as Back does. At home there's nothing to go
    // back to (there Back is an app's options): the screen stays as it was.
    // (The first touch hides the buttons' focus: the shots come after one.)
    swipe_right(t, 40, row(1), 260);
    let home = t.shot("home_before_swipe.ppm");
    swipe_right(t, 40, row(1), 260);
    let after = t.shot("home_after_swipe.ppm");
    let below_header = |s: &crate::harness::Ppm| s.px[30 * s.w * 3..].to_vec();
    t.check(below_header(&home) == below_header(&after), "a swipe to the right at home does nothing", |_| {
        "the home screen changed after a swipe to the right".into()
    });
    // The title, the header's left part: "luaboard" at home, "Settings" there.
    let title = |s: &crate::harness::Ppm| {
        (2..26).flat_map(|y| s.px[y * s.w * 3..(y * s.w + 150) * 3].to_vec()).collect::<Vec<u8>>()
    };
    let at_home = |t: &mut T, name: &str| title(&t.shot(name)) == title(&home);
    t.tap_at(60, SETTINGS);
    let opened = !at_home(t, "settings_swipe_1.ppm");
    swipe_right(t, 30, row(4), 250);
    let ok = opened && at_home(t, "settings_swipe_2.ppm");
    t.check(ok, "a swipe to the right leaves Settings, as Back does", |_| {
        format!("swipe back from Settings (opened: {opened})")
    });
    t.tap_at(60, SETTINGS);
    swipe_right(t, 170, row(0), 250); // along the brightness bar: it slides
    let ok = !at_home(t, "settings_swipe_3.ppm");
    t.check(ok, "a swipe to the right along a bar slides it and stays in Settings", |_| "swipe on a bar".into());
    settings_back(t);
    // luaboard volume and brightness: the two settings from a computer, shown
    // at once on a Settings screen that is open.
    let vol = t.eval("sound.volume()");
    let shown = t.e(&["volume"]);
    let set = t.e(&["volume", "0"]);
    let ok = shown.contains(&format!("VOLUME {vol}")) && set.contains("VOLUME 0") && t.eval("sound.volume()") == "0";
    t.check(ok, "luaboard volume shows and sets the Volume setting", |_| format!("volume: {shown} / {set}"));
    let bad = t.e(&["volume", "101"]);
    t.check(bad.contains("usage"), "luaboard volume refuses more than 100", |_| format!("volume 101: {bad}"));
    t.e(&["volume", &vol]);
    t.tap_at(60, SETTINGS);
    let lit =
        |t: &T| t.eval(&format!("local c = disp.get(250, {}) return (c >> 16) < 120 and (c & 255) > 200", row(0)));
    let set = t.e(&["brightness", "100"]);
    let full = lit(t) == "true" && t.eval("disp.brightness()") == "100";
    t.e(&["brightness", "30"]);
    let low = lit(t) == "false" && t.eval("disp.brightness()") == "30";
    t.check(
        set.contains("BRIGHTNESS 100") && full && low,
        "luaboard brightness sets it, and the open Settings shows it",
        |_| format!("brightness: {set}, at 100 lit {full}, at 30 not {low}"),
    );
    let bad = t.e(&["brightness", "5"]);
    t.check(bad.contains("usage"), "luaboard brightness refuses less than the menu's lowest", |_| {
        format!("brightness 5: {bad}")
    });
    settings_back(t);
    // An app that set its own brightness keeps it; the setting is there after it.
    t.write("lit.lua", "disp.brightness(70)\nfunction loop() end\n");
    t.e(&["put", &t.path("lit.lua"), "--app", "lit", "--run", "lit.lua"]);
    t.e(&["brightness", "40"]);
    let during = t.eval("disp.brightness()");
    t.e(&["stop"]);
    let after = t.eval("disp.brightness()");
    t.check(during == "70" && after == "40", "an app's own brightness stays until it ends", |_| {
        format!("in the app {during}, after it {after}")
    });
    t.tap_at(60, SETTINGS); // brightness back to 60 (for the reboot check)
    t.tap_at(220, row(0));
    settings_back(t);
    t.ctl(&["battery=55"]);
    let ok = t.until(2.0, |t| t.eval("sys.battery()") == "55\ttrue\ttrue");
    t.check(ok, "battery module attached: level and charging", |t| {
        format!("battery attach: {}", t.eval("sys.battery()"))
    });
    let ok = t.e(&["autorun", "hello"]).contains("isn't installed");
    t.check(ok, "autostart refuses an app that isn't installed", |_| "autorun of RAM app".into());
    let ok = t.e(&["autorun", "paint"]).contains("AUTORUN paint");
    t.check(ok, "autostart set", |_| "autorun paint".into());
    t.stop();
    t.boot();
    let ok = t.e(&["info"]).contains("running: paint/main.lua");
    t.check(ok, "autostart app runs at boot", |t| format!("autostart: {}", running(t)));
    let ok = t.eval("disp.brightness()") == "60";
    t.check(ok, "brightness kept across a reboot", |_| "brightness after reboot".into());
    let ok = !grep("^hello", &t.e(&["apps"]));
    t.check(ok, "RAM-only app gone after a reboot", |_| "RAM-only app survived a reboot".into());
    let ok = t.e(&["uninstall", "paint"]).contains("UNINSTALLED")
        && !t.work.join("nvs.bin.flash/paint").exists()
        && t.e(&["autorun"]).contains("AUTORUN off");
    t.check(ok, "uninstall removes the app and its autostart", |_| "uninstall".into());
    // a long list scrolls with the finger, while it's still down
    t.write("list/main.lua", "disp.clear(disp.BLACK)\nfunction loop() end\n");
    let list = t.path("list/main.lua");
    for i in 0..8 {
        t.e(&["put", &list, "--app", &format!("list{i}")]);
    }
    t.e(&["stop"]);
    t.until_sim(2.0, |t| t.eval(MENU_PX) == "true");
    t.advance(300); // the menu sees the new apps
    let y0 = row(ui::HOME_ROWS - 3); // an app row, above the divider
    let drag = |t: &mut T, from: i32, dir: i32| {
        for k in 0..4 {
            t.ctl(&[&format!("touch=60,{}", from + dir * k * ROW_H), "advance=50"]);
        }
        t.ctl(&["touch=-", "advance=250"]);
    };
    drag(t, y0, -1);
    t.tap_at(60, row(0)); // the first row shown: 3 rows down the list
    let ok = t.e(&["info"]).contains("running: list3/");
    t.check(ok, "dragging a list scrolls it a row per row height", |t| format!("list drag: {}", running(t)));
    t.e(&["stop"]);
    t.until_sim(2.0, |t| t.eval(MENU_PX) == "true");
    // The focus after a finger scrolled the list. Its row (list3, tapped) is the first one shown.
    t.press("A");
    let own = selected_rows(t, "own.ppm", ui::HOME_ROWS);
    drag(t, row(0), 1); // back to the top: list3 is the fourth row now
    let hidden = selected_rows(t, "hidden.ppm", ui::HOME_ROWS);
    t.press("A");
    let moved = selected_rows(t, "moved.ppm", ui::HOME_ROWS);
    t.check(
        own == [0] && hidden.is_empty() && moved == [3],
        "the focus comes back on its row, where a drag took it",
        |_| format!("selected rows: {own:?}, dragged {hidden:?}, after a button {moved:?}"),
    );
    t.press("A"); // up to list1, then the list dragged from under it
    t.press("A");
    drag(t, y0, -1);
    t.press("C"); // the focus: on the first row shown, the list stays
    let top = selected_rows(t, "top.ppm", ui::HOME_ROWS);
    t.press("B");
    let ok = top == [0] && t.e(&["info"]).contains("running: list3/");
    t.check(ok, "... or on the first row shown when its own was dragged away, without moving the list", |t| {
        format!("selected rows: {top:?}, {}", running(t))
    });
    t.stop();
}
