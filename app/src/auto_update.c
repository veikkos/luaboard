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
#include "power.h"
#include "protocol.h"
#include "screens.h"
#include "settings.h"
#include "sleep.h"
#include "update.h"
#include "vfs.h"

static const char *TAG = "auto";

static struct {
    bool active;
    uint32_t started;
    uint32_t idle_since;                /* sleep_idle_since() at the start: a touch changes it */
    bool woken;
    char app[VFS_APP_NAME_MAX];         /* the app the off stopped, "" none */
    char names[VFS_MAX_APPS][VFS_APP_NAME_MAX];   /* the apps to update, taken at the start */
    int n, i, ok;
    bool installing;                    /* names[i] is being installed */
    bool fw;                            /* the firmware is being installed */
    char why[64];                       /* the first failure, "" none */
    int shown;                          /* the progress last drawn, -1 none */
    bool was_dark;
} s;

static void failed(const char *what, const char *why)
{
    ESP_LOGW(TAG, "%s: %s", what, why);
    if (!s.why[0]) snprintf(s.why, sizeof s.why, "%s: %s", what, why);
}

/* The release it may install: known, installable from here, and running
   every installed app. */
static const update_manifest_t *fw_allowed(void)
{
    const update_manifest_t *u = update_available();
    return u && !update_manual() && !update_breaks_apps(u) ? u : NULL;
}

/* What it installed, for the toast at the next boot into the menu ("" none). */
static void note_done(const char *fw_ver)
{
    char msg[64] = "updated: ";
    if (fw_ver) snprintf(msg + strlen(msg), sizeof msg - strlen(msg), "firmware %s%s", fw_ver, s.ok ? ", " : "");
    if (s.ok) snprintf(msg + strlen(msg), sizeof msg - strlen(msg), "%d app%s", s.ok, s.ok == 1 ? "" : "s");
    if (fw_ver || s.ok) settings_store(NVS_KEY_AUTO_DONE, msg, strlen(msg));
    else settings_store(NVS_KEY_AUTO_DONE, "", 0);
}

/* Over without a reboot: the setting's off goes on (power.c). */
static void finish(void)
{
    s.active = false;
    note_done(NULL);
    if (s.why[0]) {
        ESP_LOGW(TAG, "failed %s (%d/%d apps updated)", s.why, s.ok, s.n);
        proto_eventf("auto-update failed %s", s.why);
    } else {
        ESP_LOGI(TAG, "done fw=- apps=%d/%d", s.ok, s.n);
        proto_eventf("auto-update done fw=- apps=%d/%d", s.ok, s.n);
    }
}

/* The firmware's install is over without a reboot: it failed. */
static void fw_failed(const char *why)
{
    s.fw = false;
    char off;
    settings_take(NVS_KEY_AUTO_OFF, &off, 1);
    failed("firmware", why);
    finish();
}

/* The apps are done: the firmware, if one is still allowed (the apps just
   updated may run on it now). Its boot goes straight back off
   (auto_update_boot), the app the off stopped noted for the boot after. */
static void fw_step(void)
{
    const update_manifest_t *u = fw_allowed();
    if (!u) { finish(); return; }
    power_note_resume(s.app);
    if (!s.woken) settings_store(NVS_KEY_AUTO_OFF, "\1", 1);
    note_done(u->version);
    ESP_LOGI(TAG, "done fw=%s apps=%d/%d: the firmware's reboot is next", u->version, s.ok, s.n);
    proto_eventf("auto-update done fw=%s apps=%d/%d", u->version, s.ok, s.n);
    char err[80];
    s.fw = true;
    if (!update_install(err, sizeof err)) fw_failed(err);
}

/* How far it is, on the screen while it's on (dark, nothing is drawn). The
   firmware's install has its own screen. */
static void progress(void)
{
    bool dark = sleep_active();
    if (dark || s.fw) { s.was_dark = dark; return; }
    int pct = s.n ? (s.i * 100 + (s.installing ? app_install_pct() : 0)) / s.n : 0;
    if (pct == s.shown && !s.was_dark) return;
    s.shown = pct;
    s.was_dark = false;
    char line[80];
    snprintf(line, sizeof line, "%s: %s", s.i < s.n ? s.names[s.i] : "", s.installing ? app_install_file() : "");
    screen_progress("Updating apps", line, pct, "Keep the power on.");
}

/* The install of names[i] is over or never started: the next one, then
   the firmware. */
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
    fw_step();
}

bool auto_update_start(const char *app)
{
    const update_manifest_t *u = fw_allowed();
    auto_facts_t f = {
        .auto_on = settings_update_mode() == UPDATES_AUTO,
        .fw = u != NULL,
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
    s.idle_since = sleep_idle_since();
    s.shown = -1;
    s.was_dark = true;
    snprintf(s.app, sizeof s.app, "%s", app);
    for (int i = 0; i < f.apps && s.n < VFS_MAX_APPS; i++) {
        const apps_entry_t *e = app_update_at(i);
        if (e) snprintf(s.names[s.n++], sizeof s.names[0], "%s", e->name);
    }
    ESP_LOGI(TAG, "start fw=%s apps=%d", u ? u->version : "-", s.n);
    proto_eventf("auto-update start fw=%s apps=%d", u ? u->version : "-", s.n);
    next();
    return true;
}

bool auto_update_active(void) { return s.active; }

void auto_update_poll(void)
{
    if (!s.active) return;
    buttons_sample();                   /* the menu doesn't run meanwhile: a touch still wakes the screen */
    if (!s.woken && sleep_idle_since() != s.idle_since) {
        s.woken = true;                 /* someone is there: no going off after it */
        char off;
        settings_take(NVS_KEY_AUTO_OFF, &off, 1);
    }
    if (hw_millis() - s.started > AUTO_UPDATE_MAX_MS) {
        if (s.installing) app_install_abort();
        if (s.fw) { update_install_abort(); fw_failed("took too long"); return; }
        failed(s.i < s.n ? s.names[s.i] : "-", "took too long");
        finish();
        return;
    }
    if (s.fw) {
        if (!update_installing()) fw_failed("the firmware's install failed");
        return;                         /* (else the reboot comes: ota.c) */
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

void auto_update_boot(void)
{
    char off = 0;
    if (settings_take(NVS_KEY_AUTO_OFF, &off, 1) != 1 || !off) return;
    if (hw_usb_powered()) {
        ESP_LOGI(TAG, "off after update: on USB power, a normal boot");
        return;
    }
    ESP_LOGI(TAG, "off after update");
    hw_power_off(NULL);
}
