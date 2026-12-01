/* Updates on auto: whether to install before turning off. See auto_rules.h. */
#include "auto_rules.h"

#include <stddef.h>

const char *auto_rules_skip(const auto_facts_t *f)
{
    if (!f->auto_on) return "off";
    if (!f->fw && f->apps <= 0) return "nothing";
    if (!f->online) return "no-network";
    if (!f->usb && f->battery < AUTO_UPDATE_MIN_BATTERY) return "battery";
    return NULL;
}

bool auto_rules_night(int minute_of_day, int pick)
{
    return minute_of_day >= AUTO_NIGHT_FROM_MIN + pick && minute_of_day < AUTO_NIGHT_TO_MIN;
}
