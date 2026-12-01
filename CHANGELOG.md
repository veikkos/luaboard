# Changelog

## 1.4.0 (not released yet)

Updates can install themselves.

- Settings > Updates is off, check or auto. On auto, the board installs app and firmware updates before Turn off after turns it off, or at night when it stays on.
- `luaboard restart` restarts the board.
- `luaboard volume` and `luaboard brightness` show or set the two settings from a computer.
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
