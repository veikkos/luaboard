/*
 * Updates on auto (auto_update.c): whether the device installs what it
 * found before the Turn off after setting turns it off, or at night for a
 * board that stays on. Pure logic: the caller gathers the facts.
 */
#pragma once

#include <stdbool.h>

#define AUTO_UPDATE_MIN_BATTERY 30      /* percent */
/* The night window for boards that stay on (local minutes of the day): it
   opens a minute each board picks, 0..119 after AUTO_NIGHT_FROM_MIN. */
#define AUTO_NIGHT_FROM_MIN     (3 * 60)
#define AUTO_NIGHT_TO_MIN       (5 * 60)

typedef struct {
    bool auto_on;       /* Updates is set to auto */
    bool fw;            /* a firmware release it may install: known, not manual, breaks no installed app */
    int apps;           /* installed apps with an update */
    bool online;        /* a network: Wi-Fi or the USB tether */
    int battery;        /* percent, -1 unknown */
    bool usb;           /* on USB power: the battery doesn't count */
} auto_facts_t;

/** NULL: install now. Else why not, the first of "off", "nothing",
 *  "no-network", "battery" that holds. An unknown battery counts as too low,
 *  and on USB power the battery doesn't count. */
const char *auto_rules_skip(const auto_facts_t *f);

/** Whether minute_of_day (local, 0..1439) is in tonight's window: from
 *  AUTO_NIGHT_FROM_MIN + pick (0..119) until AUTO_NIGHT_TO_MIN. */
bool auto_rules_night(int minute_of_day, int pick);
