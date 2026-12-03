#include "conn.h"

#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "app_config.h"
#include "lwip/sockets.h"
#include "net.h"
#include "tun.h"

void conn_init(conn_t *c)
{
    memset(c, 0, sizeof *c);
    c->fd = -1;
    c->tun = -1;
    c->dns = -1;
    c->state = CONN_CLOSED;
}

void conn_close(conn_t *c)
{
    if (c->dns >= 0) dns_abandon(c->dns);
    c->dns = -1;
    if (c->tls) {
        tls_free(c->tls, c->state == CONN_OPEN);   /* (its goodbye still goes out) */
        free(c->tls);
        c->tls = NULL;
    }
    if (c->tun >= 0) tun_close(c->tun);
    c->tun = -1;
    if (c->fd >= 0) close(c->fd);
    c->fd = -1;
    c->wifi_join = 0;
    c->state = CONN_CLOSED;
}

/* Made over a Wi-Fi join that is over: the network under it is gone (the
   peer may never notice, and the socket would wait on it for ever). Closed,
   "network lost". */
static bool wifi_gone(conn_t *c)
{
    if (!c->wifi_join || c->state == CONN_CLOSED) return false;
    if (net_wifi_up() && net_wifi_join() == c->wifi_join) return false;
    snprintf(c->errmsg, sizeof c->errmsg, "network lost");
    conn_close(c);
    return true;
}

/* A connection through the tether that the computer or the tether's end
   closed with a reason: that reason in errmsg. */
static bool tun_failed(conn_t *c)
{
    const char *why;
    if (c->tun < 0 || tun_state(c->tun, &why) != TUN_CLOSED || !*why) return false;
    snprintf(c->errmsg, sizeof c->errmsg, "%s", why);
    return true;
}

static void tls_failed(conn_t *c, const char *what, int rc)
{
    if (!tun_failed(c)) tls_describe(c->tls, what, rc, c->errmsg, sizeof c->errmsg);
    conn_close(c);
}

/* The bytes on the wire: the socket's, or the tether's. Bytes moved, 0 for
   none now, CONN_EOF or CONN_FAIL (the reason in err or errmsg; not closed
   yet). */
static int io_send(conn_t *c, const void *buf, size_t len)
{
    if (c->tun >= 0) {
        int n = tun_send(c->tun, buf, len);
        if (n == TUN_FAIL && !tun_failed(c)) c->err = EPIPE;   /* (the computer had closed it) */
        return n >= 0 ? n : CONN_FAIL;
    }
    ssize_t n = send(c->fd, buf, len, 0);
    if (n >= 0) return (int)n;
    if (errno == EAGAIN || errno == EWOULDBLOCK) return 0;
    c->err = errno;
    return CONN_FAIL;
}

static int io_recv(conn_t *c, void *buf, size_t cap)
{
    if (c->tun >= 0) {
        int n = tun_recv(c->tun, buf, cap);
        if (n == TUN_FAIL) tun_failed(c);
        return n >= 0 ? n : n == TUN_EOF ? CONN_EOF : CONN_FAIL;
    }
    ssize_t n = recv(c->fd, buf, cap, MSG_DONTWAIT);
    if (n > 0) return (int)n;
    if (n == 0) return CONN_EOF;
    if (errno == EAGAIN || errno == EWOULDBLOCK) return 0;
    c->err = errno;
    return CONN_FAIL;
}

/* TLS's I/O. */
static int bio_send(void *ctx, const unsigned char *buf, size_t len)
{
    int n = io_send(ctx, buf, len);
    return n > 0 ? n : n == 0 ? MBEDTLS_ERR_SSL_WANT_WRITE : -0x004E;   /* NET_SEND_FAILED */
}

static int bio_recv(void *ctx, unsigned char *buf, size_t len)
{
    int n = io_recv(ctx, buf, len);
    return n > 0 ? n : n == 0 ? MBEDTLS_ERR_SSL_WANT_READ : n == CONN_EOF ? 0 : -0x004C;   /* NET_RECV_FAILED */
}

/* This device's own control port, by any address that reaches it. Apps
   must not drive the device (install code into other apps, change its
   settings). net.c also refuses such connections when it accepts them, but
   an app could connect, send and close before that. */
static bool is_control_port(struct in_addr addr, uint16_t port)
{
    if (port != NET_TCP_PORT) return false;
    uint32_t a = ntohl(addr.s_addr);
    if (a == INADDR_ANY || (a >> 24) == 127) return true;
    struct in_addr me;
    return inet_pton(AF_INET, net_ip(), &me) == 1 && me.s_addr == addr.s_addr;
}

/* The TCP connection, once the address is known. */
static void start_connect(conn_t *c, struct in_addr addr)
{
    if (c->app && is_control_port(addr, c->port)) {
        snprintf(c->errmsg, sizeof c->errmsg, "that is this device's own control port");
        conn_close(c);
        return;
    }
    int fd = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (fd < 0) { c->err = errno; conn_close(c); return; }
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL, 0) | O_NONBLOCK);
    int one = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    struct sockaddr_in a = { .sin_family = AF_INET, .sin_port = htons(c->port), .sin_addr = addr };
    int rc = connect(fd, (struct sockaddr *)&a, sizeof a);
    int e = errno;
    c->fd = fd;
    if (rc != 0 && e != EINPROGRESS) { c->err = e; conn_close(c); return; }
    c->state = rc == 0 ? (c->tls ? CONN_HANDSHAKE : CONN_OPEN) : CONN_CONNECTING;
}

/* Wi-Fi is on its way up and there's no other way out: a connection waits.
   An app's waits through any rejoin (up to its own timeout); the firmware's
   own only for the first join, and fail at once after a loss. */
static bool waiting_for_wifi(const conn_t *c)
{
    return !tun_up() && (c->app ? net_wifi_connecting() : net_wifi_joining());
}

/* The way out: the tether's connection, or the name's lookup (the connect
   follows it in conn_step), or the connect itself for an address. NULL, or
   why it can't start. */
static const char *begin(conn_t *c)
{
    struct in_addr addr;
    bool tether = !net_wifi_up() && tun_up();       /* (the computer looks the name up) */
    bool numeric = !tether && inet_pton(AF_INET, c->host, &addr) == 1;
    if (tether) {
        const char *why;
        if ((c->tun = tun_open(c->host, c->port, &why)) < 0) return why;
        c->state = CONN_CONNECTING;
    } else {
        if (!numeric && (c->dns = dns_start(c->host)) < 0) return "too many name lookups at once";
        c->state = CONN_RESOLVING;
        c->wifi_join = net_wifi_up() ? net_wifi_join() : 0;   /* (none: the simulator's own way out) */
    }
    if (numeric) start_connect(c, addr);
    return NULL;
}

const char *conn_open(conn_t *c, const char *host, uint16_t port, bool tls, const char *ca_pem, size_t ca_len,
                      const char *cert_name,
                      bool app)
{
    conn_close(c);
    c->err = 0;
    c->errmsg[0] = 0;
    if (strlen(host) >= sizeof c->host) return "host name too long";
    snprintf(c->host, sizeof c->host, "%s", host);
    c->port = port;
    c->app = app;
    if (tls) {
        c->tls = calloc(1, sizeof *c->tls);
        const char *e = c->tls ? tls_setup(c->tls, bio_send, bio_recv, c, cert_name ? cert_name : host, ca_pem, ca_len)
                               : "out of memory";
        if (e) { conn_close(c); return e; }
    }
    if (waiting_for_wifi(c)) {
        c->state = CONN_WAITING;               /* (conn_step goes on from here) */
        return NULL;
    }
    const char *e = begin(c);
    if (e) conn_close(c);
    return e;
}

void conn_adopt(conn_t *c, int fd)
{
    conn_init(c);
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL, 0) | O_NONBLOCK);
    int one = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    c->fd = fd;
    c->wifi_join = net_wifi_up() ? net_wifi_join() : 0;
    c->state = CONN_OPEN;
}

/* CONN_CONNECTING: has it connected? False while it hasn't yet, and when
   it failed (then it's closed, the reason in err or errmsg). */
static bool connected(conn_t *c)
{
    if (c->tun >= 0) {
        const char *why;
        tun_state_t st = tun_state(c->tun, &why);
        if (st == TUN_CLOSED && *why) {
            snprintf(c->errmsg, sizeof c->errmsg, "%s", why);
            conn_close(c);
            return false;
        }
        return st != TUN_OPENING;        /* (ended normally already: it had connected, its bytes are still read) */
    }
    struct pollfd pfd = { .fd = c->fd, .events = POLLOUT };   /* connected once writable, */
    if (poll(&pfd, 1, 0) <= 0) return false;
    int e = 0;                                                 /* the error in SO_ERROR */
    socklen_t len = sizeof e;
    getsockopt(c->fd, SOL_SOCKET, SO_ERROR, &e, &len);
    if (e) { c->err = e; conn_close(c); return false; }
    return true;
}

void conn_step(conn_t *c)
{
    if (wifi_gone(c)) return;
    if (c->state == CONN_WAITING) {
        if (waiting_for_wifi(c)) return;
        const char *why = begin(c);
        if (why) {
            snprintf(c->errmsg, sizeof c->errmsg, "%s", why);
            conn_close(c);
            return;
        }
    }
    if (c->state == CONN_RESOLVING) {
        struct in_addr addr;
        int rc = dns_poll(c->dns, &addr);
        if (rc == 0) return;
        c->dns = -1;                                 /* the lookup is over, its slot freed */
        if (rc < 0) {
            snprintf(c->errmsg, sizeof c->errmsg, "cannot resolve %.96s", c->host);   /* (a long name cut) */
            conn_close(c);
            return;
        }
        start_connect(c, addr);
    }
    if (c->state == CONN_CONNECTING) {
        if (!connected(c)) return;
        c->state = c->tls ? CONN_HANDSHAKE : CONN_OPEN;
    }
    if (c->state == CONN_HANDSHAKE) {                /* (its crypto can take a while on the chip) */
        int rc = tls_handshake_step(c->tls);
        if (rc == 0) c->state = CONN_OPEN;
        else if (rc != MBEDTLS_ERR_SSL_WANT_READ && rc != MBEDTLS_ERR_SSL_WANT_WRITE) tls_failed(c, "handshake", rc);
    }
}

int conn_send(conn_t *c, const void *data, size_t len)
{
    if (wifi_gone(c) || c->state != CONN_OPEN) return c->state == CONN_CLOSED ? CONN_FAIL : 0;
    if (len == 0) return 0;
    if (c->tls) {
        int rc = mbedtls_ssl_write(&c->tls->ssl, data, len);
        if (rc >= 0) return rc;
        if (rc == MBEDTLS_ERR_SSL_WANT_WRITE || rc == MBEDTLS_ERR_SSL_WANT_READ) return 0;
        tls_failed(c, "send", rc);
        return CONN_FAIL;
    }
    int n = io_send(c, data, len);
    if (n < 0) conn_close(c);
    return n;
}

int conn_recv(conn_t *c, void *buf, size_t cap)
{
    if (wifi_gone(c) || c->state != CONN_OPEN) return c->state == CONN_CLOSED ? CONN_FAIL : 0;
    if (c->tls) {
        int rc = mbedtls_ssl_read(&c->tls->ssl, buf, cap);
        if (rc > 0) return rc;
        if (rc == MBEDTLS_ERR_SSL_WANT_READ || rc == MBEDTLS_ERR_SSL_WANT_WRITE ||
            rc == MBEDTLS_ERR_SSL_RECEIVED_NEW_SESSION_TICKET)
            return 0;
        /* (an end without a close_notify, as some servers do it, mbedTLS gives as 0 too) */
        if (rc == 0 || rc == MBEDTLS_ERR_SSL_PEER_CLOSE_NOTIFY) { conn_close(c); return CONN_EOF; }
        tls_failed(c, "receive", rc);
        return CONN_FAIL;
    }
    int n = io_recv(c, buf, cap);
    if (n < 0) conn_close(c);
    return n;
}
