/* Updates on auto: installing before Turn off after, or at night. See
   auto_update.h. */
#include "auto_update.h"

#include <stdio.h>
#include <string.h>

#include "app_config.h"
#include "app_update.h"
#include "auto_rules.h"
#include "buttons.h"
#include "clock.h"
#include "esp_log.h"
#include "esp_random.h"
#include "hw.h"
#include "menu.h"
#include "net.h"
#include "ota.h"
#include "power.h"
#include "protocol.h"
#include "screens.h"
#include "script.h"
#include "settings.h"
#include "sleep.h"
#include "update.h"
#include "vfs.h"

#ifndef ESP_PLATFORM
/* The simulator's --set night_pick= (sim_hw.h): -1 none. */
int sim_auto_night_pick(void);
#endif

static const char *TAG = "auto";

static struct {
    bool active;
    bool night;                         /* at night: nothing turns off, the app starts again */
    uint32_t started;
    uint32_t idle_since;                /* sleep_idle_since() at the start: a touch changes it */
    bool woken;
    char app[VFS_APP_NAME_MAX];         /* the app stopped for it, "" none */
    char cur[96];                       /* ... its "<app>/<file>", to start again at night */
    char names[VFS_MAX_APPS][VFS_APP_NAME_MAX];   /* the apps to update, taken at the start */
    int n, i, ok;
    bool installing;                    /* names[i] is being installed */
    bool fw;                            /* the firmware is being installed */
    char why[64];                       /* the first failure, "" none */
    int shown;                          /* the progress last drawn, -1 none */
    bool was_dark;
} s;

static int s_pick = -1;                 /* this board's minute after 03:00, 0..119 */
static int s_tried_night = -1;          /* the local day (year * 400 + day of year) it last tried */
static uint32_t s_next_look;            /* hw_millis() the night is next looked at */

static void failed(const char *what, const char *why)
{
    ESP_LOGW(TAG, "%s: %s", what, why);
    if (!s.why[0]) snprintf(s.why, sizeof s.why, "%s: %s", what, why);
}

/* An upload not saved yet, a new app or an installed one's edit (gone after
   a restart). */
static bool unsaved_uploads(void)
{
    static vfs_app_t apps[VFS_MAX_APPS];
    int n = vfs_apps(apps, VFS_MAX_APPS);
    for (int i = 0; i < n; i++)
        if (apps[i].state == VFS_RAM || apps[i].state == VFS_MODIFIED) return true;
    return false;
}

/* The release it may install: known, installable from here, not one that
   was rolled back here, and running every installed app. At night also not
   while an upload isn't saved: before an off it is lost anyway, but at night
   nobody turned the device off. */
static const update_manifest_t *fw_allowed(bool night)
{
    const update_manifest_t *u = update_available();
    if (!u || update_manual() || update_rolled_back(u->version) || update_breaks_apps(u)) return NULL;
    return night && unsaved_uploads() ? NULL : u;
}

/* What it installed, "" for nothing. */
static void done_text(char *msg, size_t cap, const char *fw_ver)
{
    msg[0] = 0;
    if (!fw_ver && !s.ok) return;
    snprintf(msg, cap, "updated: ");
    if (fw_ver) snprintf(msg + strlen(msg), cap - strlen(msg), "firmware %s%s", fw_ver, s.ok ? ", " : "");
    if (s.ok) snprintf(msg + strlen(msg), cap - strlen(msg), "%d app%s", s.ok, s.ok == 1 ? "" : "s");
}

/* ... noted for the toast at the next boot into the menu. */
static void note_done(const char *fw_ver)
{
    char msg[64];
    done_text(msg, sizeof msg, fw_ver);
    settings_store(NVS_KEY_AUTO_DONE, msg, strlen(msg));
}

/* Over without a reboot. Before an off, the off goes on (power.c); at
   night the app starts again, or the menu is back saying what changed. */
static void finish(void)
{
    s.active = false;
    if (s.why[0]) {
        ESP_LOGW(TAG, "failed %s (%d/%d apps updated)", s.why, s.ok, s.n);
        proto_eventf("auto-update failed %s", s.why);
    } else {
        ESP_LOGI(TAG, "done fw=- apps=%d/%d", s.ok, s.n);
        proto_eventf("auto-update done fw=- apps=%d/%d", s.ok, s.n);
    }
    if (!s.night) { note_done(NULL); return; }
    settings_store(NVS_KEY_AUTO_DONE, "", 0);
    buttons_reset();
    char err[200];
    if (!s.cur[0]) {
        char msg[64];
        done_text(msg, sizeof msg, NULL);
        menu_show();
        if (msg[0]) menu_toast(msg);
    } else if (script_run(s.cur, err, sizeof err)) proto_eventf("started %s", script_current());
    else proto_eventf("error %s", err);          /* the error screen is up */
}

/* The firmware's install is over without a reboot: it failed. The notes for
   its boot go: no app to start at some later boot (an off writes its own). */
static void fw_failed(const char *why)
{
    s.fw = false;
    char off;
    settings_take(NVS_KEY_AUTO_OFF, &off, 1);
    power_note_resume("");
    failed("firmware", why);
    finish();
}

/* The apps are done: the firmware, if one is still allowed (the apps just
   updated may run on it now). The app stopped for it is noted for the boot
   after. Before an off, that boot goes straight back off
   (auto_update_boot). */
static void fw_step(void)
{
    const update_manifest_t *u = fw_allowed(s.night);
    if (!u) { finish(); return; }
    char ver[sizeof u->version], err[80];
    snprintf(ver, sizeof ver, "%s", u->version);
    s.fw = true;
    if (!update_install(err, sizeof err)) { fw_failed(err); return; }
    power_note_resume(s.app);
    if (!s.night && !s.woken) settings_store(NVS_KEY_AUTO_OFF, "\1", 1);
    note_done(ver);
    ESP_LOGI(TAG, "done fw=%s apps=%d/%d: the firmware's reboot is next", ver, s.ok, s.n);
    proto_eventf("auto-update done fw=%s apps=%d/%d", ver, s.ok, s.n);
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

/* Whether to install now: NULL, or why not (auto_rules_skip). */
static const char *skip_now(bool night)
{
    auto_facts_t f = {
        .auto_on = settings_update_mode() == UPDATES_AUTO,
        .fw = fw_allowed(night) != NULL,
        .apps = app_update_count(),
        .online = net_online(),
        .battery = hw_battery_percent(),
        .usb = hw_usb_powered(),
    };
    return auto_rules_skip(&f);
}

/* Start installing, the app already stopped (`app` its folder, `cur` its
   "<app>/<file>"; "" none). */
static void begin(const char *app, const char *cur, bool night)
{
    const update_manifest_t *u = fw_allowed(night);
    memset(&s, 0, sizeof s);
    s.active = true;
    s.night = night;
    s.started = hw_millis();
    s.idle_since = sleep_idle_since();
    s.shown = -1;
    s.was_dark = true;
    snprintf(s.app, sizeof s.app, "%s", app);
    snprintf(s.cur, sizeof s.cur, "%s", cur);
    int n = app_update_count();
    for (int i = 0; i < n && s.n < VFS_MAX_APPS; i++) {
        const apps_entry_t *e = app_update_at(i);
        if (e) snprintf(s.names[s.n++], sizeof s.names[0], "%s", e->name);
    }
    ESP_LOGI(TAG, "start fw=%s apps=%d", u ? u->version : "-", s.n);
    proto_eventf("auto-update start fw=%s apps=%d", u ? u->version : "-", s.n);
    next();
}

bool auto_update_start(const char *app)
{
    const char *skip = skip_now(false);
    if (skip) {
        if (strcmp(skip, "off") && strcmp(skip, "nothing")) {
            ESP_LOGI(TAG, "skip %s (battery %d%%)", skip, hw_battery_percent());
            proto_eventf("auto-update skip %s", skip);
        }
        return false;
    }
    begin(app, "", false);
    return true;
}

bool auto_update_active(void) { return s.active; }

static int night_pick(void)
{
#ifndef ESP_PLATFORM
    if (sim_auto_night_pick() >= 0) return sim_auto_night_pick();
#endif
    if (s_pick < 0) s_pick = (int)(esp_random() % (AUTO_NIGHT_TO_MIN - AUTO_NIGHT_FROM_MIN));
    return s_pick;
}

/* A board that stays on: once a night, in its window, after AUTO_NIGHT_IDLE_MS
   without a touch, with no computer holding it awake. An app's
   sys.keep_on doesn't hold it off. Looked at once a second. */
static void night_poll(void)
{
    uint32_t now = hw_millis();
    if ((int32_t)(now - s_next_look) < 0) return;
    s_next_look = now + 1000;
    if (settings_update_mode() != UPDATES_AUTO || !clock_valid()) return;
    /* A board that turns itself off installs before that (power.c). */
    if (!hw_usb_powered() && settings_turn_off() > 0) return;
    struct tm tm;
    clock_local(clock_now(), &tm, NULL);
    int night = tm.tm_year * 400 + tm.tm_yday;
    if (night == s_tried_night || !auto_rules_night(tm.tm_hour * 60 + tm.tm_min, night_pick())) return;
    if (now - sleep_idle_since() < AUTO_NIGHT_IDLE_MS || sleep_stay_awake_left(now)) return;
    if (ota_active() || app_install_busy() || power_acting_off() || power_off_pending()) return;
    if (skip_now(true)) {               /* (nothing yet, or no network: it may come later tonight) */
        s_next_look = now + 60000;      /* (each look reads every app's app.json: once a minute) */
        return;
    }
    s_tried_night = night;
    char app[VFS_APP_NAME_MAX] = "", cur[96] = "";
    if (script_running()) {
        snprintf(cur, sizeof cur, "%s", script_current());
        script_app(app, sizeof app);
        script_stop();                  /* as sys.exit() ends it: store written, connections closed */
        proto_eventf("stopped %s (auto update)", cur);
    }
    ESP_LOGI(TAG, "night: %02d:%02d, idle %u min", tm.tm_hour, tm.tm_min, (unsigned)((now - sleep_idle_since()) / 60000));
    begin(app, cur, true);
}

void auto_update_poll(void)
{
    if (!s.active) { night_poll(); return; }
    buttons_sample();                   /* the menu doesn't run meanwhile: a touch still wakes the screen */
    if (!s.woken && sleep_idle_since() != s.idle_since) {
        s.woken = true;                 /* someone is there: no going off after it */
        char off;
        settings_take(NVS_KEY_AUTO_OFF, &off, 1);
    }
    /* The firmware is written and checked, the reboot comes in a moment:
       nothing to give up on any more. */
    if (s.fw && !update_downloading() && ota_active()) return;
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
    /* Not the new firmware's first boot: it crashed and this is the old one
       back (the bootloader went back). That boot is an ordinary one: it
       notes the rollback and says so. */
    if (!ota_just_updated()) {
        ESP_LOGW(TAG, "off after update: not the update's first boot (%s), a normal boot", ota_state());
        return;
    }
    if (hw_usb_powered()) {
        ESP_LOGI(TAG, "off after update: on USB power, a normal boot");
        return;
    }
    ESP_LOGI(TAG, "off after update");
    hw_power_off(NULL);
}
