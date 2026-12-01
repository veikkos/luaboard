/*
 * Updates on auto installs the updates the device knows about, app updates
 * first, then the firmware if a release is known that runs every installed
 * app. Only with a network (Wi-Fi or the USB tether) and, on battery, 30% or
 * more (auto_rules.h). It happens:
 *
 * - Before the Turn off after setting turns the device off (power.c). The
 *   boot into new firmware goes straight back off. A touch meanwhile keeps
 *   the device on afterwards (power.c).
 * - At night, for a board that stays on (USB power, or Turn off after
 *   never): once a night, from 03:00 plus a minute the board picks (0..119)
 *   until 05:00, after AUTO_NIGHT_IDLE_MS without a touch and with no
 *   computer holding it awake. An app's sys.keep_on doesn't hold it off.
 *   The app starts again afterwards; new firmware boots into it.
 *
 * Meanwhile the menu and apps don't run, and a touch wakes the screen, which
 * shows how far it is. A failure leaves what's installed as it was (before
 * an off, the device turns off all the same; the next off, or night, tries
 * again). All of it ends within AUTO_UPDATE_MAX_MS.
 *
 * Events: "auto-update start fw=<v|-> apps=<n>", "auto-update done fw=<v|->
 * apps=<ok>/<n>", "auto-update failed <why>", "auto-update skip <why>"
 * (before an off: auto on and something to install, but not now:
 * no-network, battery).
 */
#pragma once

#include <stdbool.h>

/** The setting is about to turn the device off, the app it ran (`app`, its
 *  folder, "" from the menu) already stopped. True: installing, and
 *  power_poll waits while auto_update_active(). False: nothing to do now. */
bool auto_update_start(const char *app);
bool auto_update_active(void);
/** In the main loop: starts the night's install when it's due; while one
 *  runs, reads the touch and the power key, moves the installs along, and
 *  gives up after AUTO_UPDATE_MAX_MS. */
void auto_update_poll(void);
/** At boot, right after power_init: the boot into firmware Updates on auto
 *  installed goes straight back off (the app it stopped still noted for
 *  the next boot), unless USB powers the board or someone touched it
 *  while it installed. */
void auto_update_boot(void);
