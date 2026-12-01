/* Updates on auto: whether to install before turning off. See auto_rules.h. */
#include "auto_rules.h"

#include <stddef.h>

const char *auto_rules_skip(const auto_facts_t *f)
{
    if (!f->auto_on) return "off";
    if (!f->fw && f->apps <= 0) return "nothing";
    if (!f->online) return "no-wifi";
    if (f->battery < AUTO_UPDATE_MIN_BATTERY) return "battery";
    return NULL;
}
