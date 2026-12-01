/*
 * Updates on auto: before the Turn off after setting turns the device off
 * (power.c), the updates it knows about are installed, app updates first.
 * Only with Updates on auto, Wi-Fi up and the battery at 30% or more
 * (auto_rules.h). Then the firmware, if a release is known that runs every
 * installed app: the boot into it goes straight back off. Meanwhile the
 * menu and apps don't run; a touch wakes the screen, which shows how far it
 * is, and keeps the device on afterwards (power.c). A failure leaves what's installed as it was; the device turns
 * off all the same, and the next off tries again. All of it ends within
 * AUTO_UPDATE_MAX_MS.
 *
 * Events: "auto-update start fw=<v|-> apps=<n>", "auto-update done fw=<v|->
 * apps=<ok>/<n>", "auto-update failed <why>", "auto-update skip <why>" (auto
 * on and something to install, but not now: no-wifi, battery).
 */
#pragma once

#include <stdbool.h>

/** The setting is about to turn the device off, the app it ran (`app`, its
 *  folder, "" from the menu) already stopped. True: installing, and
 *  power_poll waits while auto_update_active(). False: nothing to do now. */
bool auto_update_start(const char *app);
bool auto_update_active(void);
/** In the main loop: reads the touch and the power key, moves the installs
 *  along, gives up after AUTO_UPDATE_MAX_MS. */
void auto_update_poll(void);
/** At boot, right after power_init: the boot into firmware Updates on auto
 *  installed goes straight back off (the app it stopped still noted for
 *  the next boot), unless USB powers the board or someone touched it
 *  while it installed. */
void auto_update_boot(void);
