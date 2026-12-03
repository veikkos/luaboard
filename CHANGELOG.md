# Changelog

## 1.5.0

Apps can tell when the board is online and carry on the moment it is.

- Lua API 3: `net.online()` says whether the board can reach the network and how (Wi-Fi or the USB tether), `net.on` tells an app when that changes, and `net.wait_online()` waits for it in a task.
- An app's connection opened while Wi-Fi rejoins waits for it, as at boot, and says `no network` if it doesn't come in time.
- A connection over Wi-Fi ends when that Wi-Fi is lost, even if it comes back at once: its next read or write says `network lost` instead of waiting on a link that is gone. One over the USB tether stays.
- MQTT reconnects the moment the network is back. On Lua API 3 `mqtt.connect` returns at once, the client makes the first connection by itself too, `c.error` says why it isn't connected yet, and a broker's refusal is final (`c.refused`).

## 1.4.0

Updates can install themselves, and a computer can restart the board.

- Settings > Updates is off, check (as Check for updates on was, and still the default) or auto.
- On auto, the board installs app and firmware updates before Turn off after turns it off, or at night (03:00 to 05:00) when it stays on, such as on USB power.
- On auto, a firmware that won't run an installed app, or that kept crashing and was rolled back, is only offered, not installed.
- `luaboard restart` restarts the board, into its autostart app.
- `luaboard volume` and `luaboard brightness` show or set the two settings, as their bars in Settings do.
- `luaboard tether` also does a browser login an app asks for meanwhile, as `luaboard browser` does.

## 1.3.0

The USB tether and updates over USB work from Windows. A swipe right goes back.

- In the menu, a swipe to the right goes back, as Back does.
- On Windows, closing the port no longer leaves the board stuck until its reset button.
- On Windows, big transfers (updates, the tether, uploads) no longer send bytes twice.
- On Windows, the studio connects to a board's port by itself, and again after it was lost.
- A board without Wi-Fi no longer restarts when an app connects without the tether.
- A release carries the firmware's ELF, for the functions in a crash's report.

## 1.2.0

Faster on the board: drawing, JSON and Lua.

- A burst of MQTT messages no longer stops an app with a watchdog error.
- Bluetooth values sent just before a device goes out of range still come.

## 1.1.0

Apps get UDP, WebSocket and TLS to devices on the local network (Lua API 2).

- `luaboard awake` keeps the board awake while you work on it.
- Another Wi-Fi client can no longer cut a firmware update short.

## 1.0.0

Initial release.
