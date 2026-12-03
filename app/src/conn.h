/* A TCP connection out, with TLS if asked, in non-blocking steps: the name
   lookup (dns.c), the connect, the TLS handshake (tls.c), then sending and
   receiving. Over Wi-Fi, or else through the USB tether (tun.c), where the
   computer looks up the name and connects; TLS still runs here. Shared by
   the Lua sockets (lua_net.c) and the firmware's own HTTP client (httpc.c).
   A conn_t must stay where it is while it's open (TLS keeps a pointer to it). */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "dns.h"
#include "tls.h"

/* CONN_WAITING: opened while Wi-Fi was still joining (an app started at
   boot is there first): it goes on once the network is up, or the join has
   failed (and then fails as without a network). */
typedef enum { CONN_WAITING, CONN_RESOLVING, CONN_CONNECTING, CONN_HANDSHAKE, CONN_OPEN, CONN_CLOSED } conn_state_t;

typedef struct {
    conn_state_t state;
    int fd;
    int tun;                   /* >= 0: through the USB tether, tun.c's handle (fd unused) */
    tls_t *tls;                /* NULL: plain TCP */
    int dns;                   /* CONN_RESOLVING: the lookup's slot */
    uint16_t port;
    bool app;                  /* an app's: never to this device's own control port */
    uint32_t wifi_join;        /* > 0: over Wi-Fi, joined that time (net_wifi_join); ends with it */
    char host[DNS_HOST_MAX];
    int err;                   /* errno of a failed connect, send or receive */
    char errmsg[112];          /* why it closed otherwise (lookup, TLS); before err */
} conn_t;

#define CONN_EOF  (-1)         /* the peer closed the connection */
#define CONN_FAIL (-2)         /* an error: closed, the reason in err or errmsg */

/** A closed connection, to open or adopt. */
void conn_init(conn_t *c);
/** Start connecting to host:port, with TLS if tls (trusting ca_pem, else
 *  the built-in CAs; the certificate has to be for cert_name, or for host
 *  when that is NULL). NULL if under way, or already failed (closed, the
 *  reason in err or errmsg); else why it can't start (left closed). */
const char *conn_open(conn_t *c, const char *host, uint16_t port, bool tls, const char *ca_pem, size_t ca_len,
                      const char *cert_name, bool app);
/** A connection that came in (accept): open, plain TCP. */
void conn_adopt(conn_t *c, int fd);
/** Move the wait for the network, the lookup, the connect or the handshake
 *  on, while state < CONN_OPEN. A connection over Wi-Fi ends ("network
 *  lost") once that Wi-Fi is gone, though it rejoins: here, or at its next
 *  send or receive. One through the tether isn't touched. */
void conn_step(conn_t *c);
/** Bytes sent (0: none now) or CONN_FAIL. */
int conn_send(conn_t *c, const void *data, size_t len);
/** Bytes received (0: nothing yet), CONN_EOF or CONN_FAIL. */
int conn_recv(conn_t *c, void *buf, size_t cap);
/** Close it (a TLS session that's open says goodbye first). err and errmsg stay. */
void conn_close(conn_t *c);
