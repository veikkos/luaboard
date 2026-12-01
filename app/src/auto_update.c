/* Updates on auto: installing before Turn off after. See auto_update.h. */
#include "auto_update.h"

#include <stdio.h>
#include <string.h>

#include "app_config.h"
#include "app_update.h"
#include "auto_rules.h"
#include "buttons.h"
#include "esp_log.h"
#include "hw.h"
#include "net.h"
#include "protocol.h"
#include "screens.h"
#include "settings.h"
#include "sleep.h"
#include "vfs.h"

static const char *TAG = "auto";

static struct {
    bool active;
    uint32_t started;
    char names[VFS_MAX_APPS][VFS_APP_NAME_MAX];   /* the apps to update, taken at the start */
    int n, i, ok;
    bool installing;                    /* names[i] is being installed */
    char why[64];                       /* the first failure, "" none */
    int shown;                          /* the progress last drawn, -1 none */
    bool was_dark;
} s;

static void failed(const char *app, const char *why)
{
    ESP_LOGW(TAG, "%s: %s", app, why);
    if (!s.why[0]) snprintf(s.why, sizeof s.why, "%s: %s", app, why);
}

static void finish(void)
{
    s.active = false;
    if (s.ok) {
        char msg[64];
        snprintf(msg, sizeof msg, "updated: %d app%s", s.ok, s.ok == 1 ? "" : "s");
        settings_store(NVS_KEY_AUTO_DONE, msg, strlen(msg));
    }
    if (s.why[0]) {
        ESP_LOGW(TAG, "failed %s (%d/%d apps updated)", s.why, s.ok, s.n);
        proto_eventf("auto-update failed %s", s.why);
    } else {
        ESP_LOGI(TAG, "done fw=- apps=%d/%d", s.ok, s.n);
        proto_eventf("auto-update done fw=- apps=%d/%d", s.ok, s.n);
    }
}

/* How far it is, on the screen while it's on (dark, nothing is drawn). */
static void progress(void)
{
    bool dark = sleep_active();
    if (dark) { s.was_dark = true; return; }
    int pct = s.n ? (s.i * 100 + (s.installing ? app_install_pct() : 0)) / s.n : 0;
    if (pct == s.shown && !s.was_dark) return;
    s.shown = pct;
    s.was_dark = false;
    char line[80];
    snprintf(line, sizeof line, "%s: %s", s.i < s.n ? s.names[s.i] : "", s.installing ? app_install_file() : "");
    screen_progress("Updating apps", line, pct, "Keep the power on.");
}

/* The install of names[i] is over or never started: the next one. */
static void next(void)
{
    char err[64];
    while (s.i < s.n) {
        if (app_install_start(s.names[s.i], err, sizeof err)) {
            s.installing = true;
            return;
        }
        failed(s.names[s.i], err);
        s.i++;
    }
    finish();
}

bool auto_update_start(const char *app)
{
    (void)app;
    auto_facts_t f = {
        .auto_on = settings_update_mode() == UPDATES_AUTO,
        .fw = false,
        .apps = app_update_count(),
        .online = net_online(),
        .battery = hw_battery_percent(),
    };
    const char *skip = auto_rules_skip(&f);
    if (skip) {
        if (strcmp(skip, "off") && strcmp(skip, "nothing")) {
            ESP_LOGI(TAG, "skip %s (battery %d%%)", skip, f.battery);
            proto_eventf("auto-update skip %s", skip);
        }
        return false;
    }
    memset(&s, 0, sizeof s);
    s.active = true;
    s.started = hw_millis();
    s.shown = -1;
    s.was_dark = true;
    for (int i = 0; i < f.apps && s.n < VFS_MAX_APPS; i++) {
        const apps_entry_t *e = app_update_at(i);
        if (e) snprintf(s.names[s.n++], sizeof s.names[0], "%s", e->name);
    }
    ESP_LOGI(TAG, "start fw=- apps=%d", s.n);
    proto_eventf("auto-update start fw=- apps=%d", s.n);
    next();
    return true;
}

bool auto_update_active(void) { return s.active; }

void auto_update_poll(void)
{
    if (!s.active) return;
    buttons_sample();                   /* the menu doesn't run meanwhile: a touch still wakes the screen */
    if (hw_millis() - s.started > AUTO_UPDATE_MAX_MS) {
        if (s.installing) app_install_abort();
        failed(s.i < s.n ? s.names[s.i] : "-", "took too long");
        finish();
        return;
    }
    if (s.installing) {
        if (app_install_busy()) { progress(); return; }
        s.installing = false;
        const char *why = app_install_result();
        if (why) failed(s.names[s.i], why);
        else s.ok++;
        s.i++;
        next();
    }
    if (s.active) progress();
}
