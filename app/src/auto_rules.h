/*
 * Updates on auto (auto_update.c): whether the device installs what it
 * found before the Turn off after setting turns it off. Pure logic: the
 * caller gathers the facts.
 */
#pragma once

#include <stdbool.h>

#define AUTO_UPDATE_MIN_BATTERY 30      /* percent */

typedef struct {
    bool auto_on;       /* Updates is set to auto */
    bool fw;            /* a firmware release it may install: known, not manual, breaks no installed app */
    int apps;           /* installed apps with an update */
    bool online;        /* Wi-Fi up */
    int battery;        /* percent, -1 unknown */
} auto_facts_t;

/** NULL: install now. Else why not, the first of "off", "nothing",
 *  "no-wifi", "battery" that holds. An unknown battery counts as too low. */
const char *auto_rules_skip(const auto_facts_t *f);
