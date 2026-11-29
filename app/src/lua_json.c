/*
 * json.decode's parser, in C: the one in Lua took about 23 us a byte on the
 * board. json.lua calls it and keeps the rest (json.null, the arrays' mark,
 * the error value instead of an error, the wait for the next tick).
 *
 * It decodes a step at a time: d:step(n) goes on until n more values are in
 * their containers, so a big text can be spread over ticks. Nothing is
 * recursive in C: the containers still open are in a Lua table (the
 * decoder's user values), as are the keys waiting for their values.
 *
 * What it accepts and the errors it gives are those of the Lua parser it
 * replaces, position for position (s50_lua_api.rs): a number is what
 * '^-?%d+%.?%d*[eE]?[-+]?%d*' matches and tonumber() reads, a float with an
 * integer value becomes an integer, raw control characters and broken UTF-8
 * in strings pass as they are. Only a \u escape is stricter: four hex
 * digits (tonumber(hex, 16) took a sign and spaces too).
 */
#include "lua_json.h"

#include <stdbool.h>
#include <string.h>

#include "lauxlib.h"

#define MT "luaboard.json_decoder"

/* The decoder's user values. */
enum { UV_TEXT = 1, UV_NULL, UV_ARRAY_MT, UV_OPEN, UV_KEYS, UV_N = UV_KEYS };

/* What comes next: a value, or what follows a value in its container. */
enum { WANT_VALUE, WANT_AFTER, DONE };

typedef struct {
    size_t pos;              /* next byte, from 0 */
    int want;
    int depth;               /* containers open */
} dec_t;

/* One step's view of a decoder: the text and the stack slots of the user
   values (open containers; per container false for an array, true for an
   object, or the key whose value comes next). */
typedef struct {
    lua_State *L;
    dec_t *d;
    const char *s;
    size_t n;
    int null, array_mt, open, keys;
} step_t;

static int line_of(const char *s, size_t pos)
{
    int line = 1;
    for (size_t i = 0; i < pos; i++) line += s[i] == '\n';
    return line;
}

/* Raise "json: <why> at line L (position P)", P counted from 1. */
static int fail(step_t *t, size_t pos, const char *why)
{
    return luaL_error(t->L, "json: %s at line %d (position %d)", why, line_of(t->s, pos), (int)pos + 1);
}

static int fail_char(step_t *t, size_t pos)
{
    if (pos >= t->n) return fail(t, pos, "unexpected end");
    char why[16] = "unexpected ' '";
    why[12] = t->s[pos];
    return fail(t, pos, why);
}

static size_t skip(step_t *t, size_t p)
{
    while (p < t->n && (t->s[p] == ' ' || t->s[p] == '\t' || t->s[p] == '\r' || t->s[p] == '\n')) p++;
    return p;
}

static int hex4(const char *s, size_t n, size_t p)
{
    if (p + 4 > n) return -1;
    int v = 0;
    for (int i = 0; i < 4; i++) {
        char c = s[p + i];
        int d = c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : c >= 'A' && c <= 'F' ? c - 'A' + 10 : -1;
        if (d < 0) return -1;
        v = v * 16 + d;
    }
    return v;
}

/* cp as UTF-8 (lone surrogates too, as Lua's utf8.char writes them). */
static void add_utf8(luaL_Buffer *b, unsigned cp)
{
    if (cp < 0x80) { luaL_addchar(b, (char)cp); return; }
    if (cp < 0x800) {
        luaL_addchar(b, (char)(0xC0 | cp >> 6));
    } else {
        if (cp < 0x10000) {
            luaL_addchar(b, (char)(0xE0 | cp >> 12));
        } else {
            luaL_addchar(b, (char)(0xF0 | cp >> 18));
            luaL_addchar(b, (char)(0x80 | (cp >> 12 & 0x3F)));
        }
        luaL_addchar(b, (char)(0x80 | (cp >> 6 & 0x3F)));
    }
    luaL_addchar(b, (char)(0x80 | (cp & 0x3F)));
}

/* The string whose opening quote is at p: pushed; returns the position
   after its closing quote. */
static size_t string_at(step_t *t, size_t p)
{
    const char *s = t->s;
    size_t i = p + 1, j = i;
    while (j < t->n && s[j] != '"' && s[j] != '\\') j++;
    if (j < t->n && s[j] == '"') {                      /* no escapes */
        lua_pushlstring(t->L, s + i, j - i);
        return j + 1;
    }
    luaL_Buffer b;
    luaL_buffinit(t->L, &b);
    for (;;) {
        while (j < t->n && s[j] != '"' && s[j] != '\\') j++;
        if (j >= t->n) fail(t, p, "unterminated string");
        luaL_addlstring(&b, s + i, j - i);
        if (s[j] == '"') break;
        char e = j + 1 < t->n ? s[j + 1] : 0;
        if (e == 'u') {
            int cp = hex4(s, t->n, j + 2);
            if (cp < 0) fail(t, j, "bad \\u escape");
            i = j + 6;
            if (cp >= 0xD800 && cp <= 0xDBFF && i + 1 < t->n && s[i] == '\\' && s[i + 1] == 'u') {
                int lo = hex4(s, t->n, i + 2);
                if (lo >= 0xDC00 && lo <= 0xDFFF) {
                    cp = 0x10000 + (cp - 0xD800) * 0x400 + (lo - 0xDC00);
                    i += 6;
                }
            }
            add_utf8(&b, (unsigned)cp);
        } else {
            const char *from = "\"\\/bfnrt", *to = "\"\\/\b\f\n\r\t";
            const char *k = e ? strchr(from, e) : NULL;
            if (!k) fail(t, j, "bad escape");
            luaL_addchar(&b, to[k - from]);
            i = j + 2;
        }
        j = i;
    }
    luaL_pushresult(&b);
    return j + 1;
}

/* A number at p, as the Lua parser read it: pushed, and the position after
   it; 0 (nothing pushed) when it isn't one. */
static size_t number_at(step_t *t, size_t p)
{
    const char *s = t->s;
    size_t q = p, n = t->n;
#define DIGITS() while (q < n && s[q] >= '0' && s[q] <= '9') q++
    if (q < n && s[q] == '-') q++;
    size_t d0 = q;
    DIGITS();
    if (q == d0) return 0;
    if (q < n && s[q] == '.') q++;
    DIGITS();
    if (q < n && (s[q] == 'e' || s[q] == 'E')) q++;
    if (q < n && (s[q] == '-' || s[q] == '+')) q++;
    DIGITS();
#undef DIGITS
    char buf[64];
    if (q - p >= sizeof buf) {                          /* (a long one: through Lua) */
        lua_pushlstring(t->L, s + p, q - p);
        size_t ok = lua_stringtonumber(t->L, lua_tostring(t->L, -1));
        lua_remove(t->L, ok ? -2 : -1);
        if (!ok) return 0;
    } else {
        memcpy(buf, s + p, q - p);
        buf[q - p] = 0;
        if (!lua_stringtonumber(t->L, buf)) return 0;
    }
    if (!lua_isinteger(t->L, -1)) {                     /* math.tointeger(v) or v */
        int exact;
        lua_Integer i = lua_tointegerx(t->L, -1, &exact);
        if (exact) {
            lua_pop(t->L, 1);
            lua_pushinteger(t->L, i);
        }
    }
    return q;
}

static void open_container(step_t *t, bool object)
{
    lua_State *L = t->L;
    lua_newtable(L);
    t->d->depth++;
    lua_pushvalue(L, -1);
    lua_rawseti(L, t->open, t->d->depth);
    lua_pushboolean(L, object);
    lua_rawseti(L, t->keys, t->d->depth);
    lua_pop(L, 1);
}

/* The innermost container, closed: pushed. */
static void close_container(step_t *t)
{
    lua_State *L = t->L;
    lua_rawgeti(L, t->open, t->d->depth);
    lua_pushnil(L);
    lua_rawseti(L, t->open, t->d->depth);
    lua_pushnil(L);
    lua_rawseti(L, t->keys, t->d->depth);
    t->d->depth--;
}

/* A member's key and its ':' from p (after a '{' or a ','); the key waits
   for its value in t->keys. Returns the position of the value. */
static size_t key_at(step_t *t, size_t p)
{
    p = skip(t, p);
    if (p >= t->n || t->s[p] != '"') fail(t, p, "object key expected");
    p = string_at(t, p);
    lua_rawseti(t->L, t->keys, t->d->depth);
    p = skip(t, p);
    if (p >= t->n || t->s[p] != ':') fail(t, p, "':' expected");
    return p + 1;
}

/* The value on top of the stack goes into the innermost container, or is
   the result. Returns 1 when it went into a container (a value counted). */
static int put(step_t *t)
{
    lua_State *L = t->L;
    dec_t *d = t->d;
    if (d->depth == 0) {
        d->want = DONE;
        return 0;
    }
    lua_rawgeti(L, t->open, d->depth);
    lua_rawgeti(L, t->keys, d->depth);
    if (lua_type(L, -1) == LUA_TSTRING) {               /* an object's member: t[key] = v */
        lua_pushvalue(L, -3);
        lua_rawset(L, -3);
        lua_pushboolean(L, 1);
        lua_rawseti(L, t->keys, d->depth);
        lua_pop(L, 2);
    } else {                                           /* an array's next element */
        lua_pop(L, 1);
        lua_pushvalue(L, -2);
        lua_rawseti(L, -2, (lua_Integer)lua_rawlen(L, -2) + 1);
        lua_pop(L, 2);
    }
    d->want = WANT_AFTER;
    return 1;
}

/* The value at d->pos: a scalar or a closed empty container is pushed (and
   1 returned); an opened container is left open (0). */
static int value(step_t *t)
{
    dec_t *d = t->d;
    const char *s = t->s;
    size_t p = skip(t, d->pos), n = t->n;
    char c = p < n ? s[p] : 0;
    if (c == '{' || c == '[') {
        bool object = c == '{';
        open_container(t, object);
        size_t q = skip(t, p + 1);
        if (q < n && s[q] == (object ? '}' : ']')) {    /* empty */
            close_container(t);
            if (!object) {
                lua_pushvalue(t->L, t->array_mt);
                lua_setmetatable(t->L, -2);
            }
            d->pos = q + 1;
            return 1;
        }
        d->pos = object ? key_at(t, p + 1) : p + 1;
        return 0;
    }
    if (c == '"') { d->pos = string_at(t, p); return 1; }
    if (c == 't' && n - p >= 4 && !memcmp(s + p, "true", 4)) { lua_pushboolean(t->L, 1); d->pos = p + 4; return 1; }
    if (c == 'f' && n - p >= 5 && !memcmp(s + p, "false", 5)) { lua_pushboolean(t->L, 0); d->pos = p + 5; return 1; }
    if (c == 'n' && n - p >= 4 && !memcmp(s + p, "null", 4)) { lua_pushvalue(t->L, t->null); d->pos = p + 4; return 1; }
    size_t q = number_at(t, p);
    if (q) { d->pos = q; return 1; }
    return fail_char(t, p);
}

/* What follows a value in the innermost container: its end (the container
   is pushed, 1) or a ',' and what comes next (0). */
static int after(step_t *t)
{
    dec_t *d = t->d;
    size_t p = skip(t, d->pos);
    lua_rawgeti(t->L, t->keys, d->depth);
    bool object = lua_toboolean(t->L, -1);
    lua_pop(t->L, 1);
    char c = p < t->n ? t->s[p] : 0;
    if (c == (object ? '}' : ']')) {
        close_container(t);
        d->pos = p + 1;
        return 1;
    }
    if (c != ',') fail(t, p, object ? "',' or '}' expected" : "',' or ']' expected");
    d->pos = object ? key_at(t, p + 1) : p + 1;
    d->want = WANT_VALUE;
    return 0;
}

static int dec_step(lua_State *L)
{
    dec_t *d = luaL_checkudata(L, 1, MT);
    lua_Integer budget = luaL_optinteger(L, 2, 1000);
    lua_settop(L, 1);
    step_t t = { .L = L, .d = d };
    for (int i = UV_TEXT; i <= UV_N; i++) lua_getiuservalue(L, 1, i);
    t.s = lua_tolstring(L, 1 + UV_TEXT, &t.n);
    t.null = 1 + UV_NULL;
    t.array_mt = 1 + UV_ARRAY_MT;
    t.open = 1 + UV_OPEN;
    t.keys = 1 + UV_KEYS;
    lua_Integer count = 0;
    while (d->want != DONE) {
        if (count >= budget) {
            lua_pushboolean(L, 0);
            return 1;
        }
        int pushed = d->want == WANT_VALUE ? value(&t) : after(&t);
        if (pushed) count += put(&t);
    }
    /* The whole text is one value: only white space may follow it. */
    size_t p = skip(&t, d->pos);
    if (p < t.n) fail(&t, p, "trailing characters");
    lua_pushboolean(L, 1);
    lua_insert(L, -2);
    return 2;
}

int lua_json_decoder(lua_State *L)
{
    luaL_checktype(L, 1, LUA_TSTRING);
    dec_t *d = lua_newuserdatauv(L, sizeof *d, UV_N);
    *d = (dec_t){ .want = WANT_VALUE };
    for (int i = 1; i <= 3; i++) {                      /* text, null, array_mt */
        lua_pushvalue(L, i);
        lua_setiuservalue(L, -2, i);
    }
    lua_newtable(L);
    lua_setiuservalue(L, -2, UV_OPEN);
    lua_newtable(L);
    lua_setiuservalue(L, -2, UV_KEYS);
    if (luaL_newmetatable(L, MT)) {
        lua_newtable(L);
        lua_pushcfunction(L, dec_step);
        lua_setfield(L, -2, "step");
        lua_setfield(L, -2, "__index");
    }
    lua_setmetatable(L, -2);
    return 1;
}
