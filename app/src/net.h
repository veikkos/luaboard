/*
 * Wi-Fi link: joins the stored network and serves the luaboard protocol on
 * TCP port NET_TCP_PORT to one client at a time (the newest wins). The device
 * announces itself via mDNS as luaboard.local, service _luaboard._tcp.
 */
#pragma once

#include <stdbool.h>

#include <stddef.h>
#include <stdint.h>
#include "esp_err.h"

/** Start Wi-Fi if credentials are stored. Call once at boot, after NVS. */
void net_init(void);
/** Reconnects, listener, client accept. Call from the main loop. */
void net_poll(void);
/** Store credentials and (re)connect. Empty ssid = forget them and turn Wi-Fi off. */
esp_err_t net_set_credentials(const char *ssid, const char *password);
/** Status as "key=value" pairs: state, ssid (hex), ip, rssi, port, client. */
void net_status(char *out, size_t len);
/** "off" (no network set), "connecting" (joining, or rejoining) or "connected". */
const char *net_state(void);
/** Signal strength of the network in dBm (negative), 0 if not connected. */
int net_rssi(void);
/** Not joined, and at least one try to join has failed: the network isn't
 *  there (out of range, switched off) or doesn't let it in. It keeps trying. */
bool net_wifi_failing(void);
/** Joining, and no try has failed: it should be up in a moment (after a
 *  start, where an app runs before the network is there). */
bool net_wifi_joining(void);
/** Joining or rejoining: a network is set up and not joined (yet). */
bool net_wifi_connecting(void);
/** Drop every Wi-Fi client, telling a logged-in one why (pairing changed). */
void net_drop_clients(const char *why);
/** "1.2.3.4" when connected, "-" otherwise. */
const char *net_ip(void);
/** Joined the Wi-Fi network (has an address). */
bool net_wifi_up(void);
/** Which time Wi-Fi was joined since the start (1, 2, ...): a connection
 *  made over one join is dead once it's another, or none. */
uint32_t net_wifi_join(void);
/** The device can reach the internet: over Wi-Fi, or else the USB tether
 *  (tun.c). Ask this, not the Wi-Fi state, before anything that goes online
 *  (update checks, installs). */
bool net_online(void);
/** The way out: "wifi" (Wi-Fi wins when both are up), "tether", or NULL
 *  when there's none. */
const char *net_link(void);
