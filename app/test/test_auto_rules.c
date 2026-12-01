#include "auto_rules.h"
#include "check.h"

#include <string.h>

void test_auto_rules(int *total, int *failed);

static int is(const char *got, const char *want)
{
    if (!got || !want) return got == want;
    return !strcmp(got, want);
}

/* Whether Updates on auto installs before Turn off after turns the device
   off: auto on, something to install, Wi-Fi, and battery 30% or more. */
void test_auto_rules(int *total, int *failed)
{
    const auto_facts_t base = { .auto_on = true, .apps = 1, .online = true, .battery = 30 };
    auto_facts_t f = base;
    CHECK(is(auto_rules_skip(&f), NULL));
    f = base, f.auto_on = false;
    CHECK(is(auto_rules_skip(&f), "off"));
    f = base, f.apps = 0, f.fw = false;
    CHECK(is(auto_rules_skip(&f), "nothing"));
    f = base, f.apps = 0, f.fw = true;
    CHECK(is(auto_rules_skip(&f), NULL));
    f = base, f.online = false;
    CHECK(is(auto_rules_skip(&f), "no-network"));
    f = base, f.battery = 29;
    CHECK(is(auto_rules_skip(&f), "battery"));
    f = base, f.battery = -1;                       /* unknown */
    CHECK(is(auto_rules_skip(&f), "battery"));
    f = base, f.auto_on = false, f.apps = 0;        /* off comes first */
    CHECK(is(auto_rules_skip(&f), "off"));
    f = base, f.usb = true, f.battery = -1;         /* on USB power the battery doesn't count */
    CHECK(is(auto_rules_skip(&f), NULL));
    f = base, f.usb = false, f.battery = -1;
    CHECK(is(auto_rules_skip(&f), "battery"));

    /* The night's window: from 03:00 plus the board's pick (0..119
       minutes) until 05:00, local minutes of the day. */
    CHECK(!auto_rules_night(179, 0));
    CHECK(auto_rules_night(180, 0));
    CHECK(auto_rules_night(299, 0));
    CHECK(!auto_rules_night(300, 0));
    CHECK(auto_rules_night(180 + 47, 47));
    CHECK(!auto_rules_night(180 + 46, 47));
    CHECK(auto_rules_night(299, 119));
    CHECK(!auto_rules_night(1439, 0) && !auto_rules_night(0, 0));

    *total += check_total;
    *failed += check_failed;
}
