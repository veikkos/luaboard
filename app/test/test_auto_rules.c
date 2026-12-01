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
    CHECK(is(auto_rules_skip(&f), "no-wifi"));
    f = base, f.battery = 29;
    CHECK(is(auto_rules_skip(&f), "battery"));
    f = base, f.battery = -1;                       /* unknown */
    CHECK(is(auto_rules_skip(&f), "battery"));
    f = base, f.auto_on = false, f.apps = 0;        /* off comes first */
    CHECK(is(auto_rules_skip(&f), "off"));

    *total += check_total;
    *failed += check_failed;
}
