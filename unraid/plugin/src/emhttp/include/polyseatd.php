<?php
declare(strict_types=1);
/* The Seats tab uses the daemon's normal login. Only its scoped session cookie is relayed. */
require_once __DIR__ . '/lib.php';

const PSD_PROXY_URL = '/plugins/polyseat-unraid/include/polyseatd.php';
const PSD_COOKIE = 'incus_seats_session';
const PSD_MAX_PATH = 2048;
const PSD_STREAM_SECONDS = 1800; // an event stream is re-opened by the browser after this

/** Where the running play session wrote its listen address and state directory (tests define PSD_RUN_FILE). */
function psd_run_file(): string { return defined('PSD_RUN_FILE') ? PSD_RUN_FILE : '/var/run/polyseat-unraid/polyseatd.json'; }

/** Only the daemon's static files and its API, and nothing that could climb out of them. */
function psd_path_ok(string $p): bool
{
    if ($p === '' || strlen($p) > PSD_MAX_PATH || preg_match('~[\x00-\x20\x7f\\\\#]~', $p) === 1 || $p[0] !== '/') {
        return false;
    }
    $path = explode('?', $p, 2)[0];
    if (preg_match('~(?:^|/)[.]{1,2}(?:/|$)~', rawurldecode($path)) === 1 || str_contains($path, '//') || str_contains($path, ':')
        || preg_match('~%(2f|5c|00)~i', $path) === 1) {
        return false;
    }
    return $path === '/' || $path === '/app.js' || $path === '/style.css'
        || (str_starts_with($path, '/api/') && strlen($path) > 5);
}

/**
 * The running daemon, or null while no play session runs (or its files are not usable).
 *
 * @return array{base:string,cainfo:string}|null
 */
function psd_target(): ?array
{
    $run = @file_get_contents(psd_run_file());
    $cfg = is_string($run) ? json_decode($run, true) : null;
    if (!is_array($cfg) || !is_string($cfg['listen'] ?? null) || !is_string($cfg['state_dir'] ?? null)
        || preg_match('~^[0-9]{1,3}(?:\.[0-9]{1,3}){3}:[0-9]{1,5}$~D', $cfg['listen']) !== 1
        || preg_match('~^/[A-Za-z0-9._/@+-]{1,200}$~D', $cfg['state_dir']) !== 1 || str_contains($cfg['state_dir'], '..')) {
        return null;
    }
    $base = defined('PSD_BASE_OVERRIDE') ? PSD_BASE_OVERRIDE : 'https://' . $cfg['listen'];
    return ['base' => $base, 'cainfo' => $cfg['state_dir'] . '/tls/cert.pem'];
}

/** Sent to the iframe before app.js: every /api/ call and the event stream go through this proxy, writes carry the CSRF token. */
function psd_shim(string $csrf): string
{
    $proxy = psu_json_inline(PSD_PROXY_URL);
    $token = psu_json_inline($csrf);
    return <<<JS
<script>
(function () {
  var P = {$proxy}, T = {$token};
  if (window.frameElement) {
    var host = getComputedStyle(window.frameElement);
    var root = document.documentElement.style;
    var colors = {'--bg':'--background-color', '--card':'--mild-background-color', '--line':'--border-color',
                  '--text':'--text-color', '--dim':'--alt-text-color'};
    Object.keys(colors).forEach(function (key) {
      var value = host.getPropertyValue(colors[key]).trim();
      if (value) { root.setProperty(key, value); }
    });
    root.colorScheme = window.frameElement.closest('.psu-light') ? 'light' : 'dark';
  }
  function map(u) {
    var s = typeof u === 'string' ? u : (u && (u.href || u.url));
    if (typeof s !== 'string') { return null; }
    var a;
    try { a = new URL(s, location.href); } catch (e) { return null; }
    if (a.origin !== location.origin || a.pathname.indexOf('/api/') !== 0) { return null; }
    return P + '?p=' + encodeURIComponent(a.pathname + a.search);
  }
  var f = window.fetch;
  window.fetch = function (input, init) {
    var m = map(input);
    if (m === null) { return f.call(this, input, init); }
    var o = Object.assign({}, init || {});
    var method = String(o.method || (input && input.method) || 'GET').toUpperCase();
    var h = new Headers(o.headers || (input && input.headers) || {});
    if (method !== 'GET' && method !== 'HEAD') { h.set('X-CSRF-Token', T); h.set('X-Polyseat-CSRF', T); }
    o.headers = h;
    return f.call(this, (typeof input === 'string' || input instanceof URL) ? m : new Request(m, input), o);
  };
  // PUT keeps the multipart stream intact, including repeated files and their relative paths.
  var open = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (method, url) {
    var mapped = map(url);
    if (mapped === null || method !== 'POST') { return open.apply(this, arguments); }
    open.call(this, 'PUT', mapped);
    this.setRequestHeader('X-Polyseat-Upload', '1');
    this.setRequestHeader('X-Polyseat-CSRF', T);
  };
  var E = window.EventSource;
  if (E) {
    var W = function (u, o) { var m = map(u); return new E(m === null ? u : m, o); };
    W.prototype = E.prototype;
    ['CONNECTING', 'OPEN', 'CLOSED'].forEach(function (k) { W[k] = E[k]; });
    window.EventSource = W;
  }
})();
</script>

JS;
}

/** The daemon's index page with its two absolute references pointed at this proxy and the shim in front of app.js. */
function psd_rewrite_index(string $html, string $csrf): ?string
{
    $css = '<link rel="stylesheet" href="/style.css">';
    $js = '<script src="/app.js"></script>';
    if (substr_count($html, $css) !== 1 || substr_count($html, $js) !== 1) {
        return null; // a daemon whose page this proxy does not know: say so instead of serving something half-working
    }
    $html = str_replace($css, '<meta name="polyseat-unraid"><link rel="stylesheet" href="' . PSD_PROXY_URL . '?p=%2Fstyle.css">', $html);
    $html = str_replace('</head>', '<style>#library-body{overflow-x:auto}</style></head>', $html);
    return str_replace($js, psd_shim($csrf) . '<script src="' . PSD_PROXY_URL . '?p=%2Fapp.js"></script>', $html);
}

/** @return array{0:int,1:array<string,string>,2:string} */
function psd_message(int $status, string $wantsJson, string $text): array
{
    $safe = [
        'Cache-Control' => 'no-store', 'X-Content-Type-Options' => 'nosniff', 'X-Frame-Options' => 'SAMEORIGIN',
    ];
    if ($wantsJson === 'json') {
        return [$status, $safe + ['Content-Type' => 'application/json; charset=utf-8'],
                (string)json_encode(['ok' => false, 'error' => $text])];
    }
    $e = psu_e($text);
    return [$status, $safe + ['Content-Type' => 'text/html; charset=utf-8'],
            '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">'
            . '<style>body{font:15px/1.5 system-ui,sans-serif;margin:0;display:grid;place-items:center;min-height:60vh;'
            . 'color:#888;text-align:center}</style><p>' . $e . '</p>'];
}

/**
 * Serve one request. $req: method, p, csrf (X-Polyseat-CSRF), fetch_site (Sec-Fetch-Site), content_type, accept, last_event_id,
 * length (Content-Length), input (raw body stream), upload (multipart via PUT), session (the scoped daemon cookie).
 * $sink receives ('status', int), ('header', name, value) and ('body', chunk); a body call that returns false ends the stream.
 *
 * @return int the status that was sent
 */
function psd_proxy(array $req, callable $sink): int
{
    $send = function (array $msg) use ($sink): int {
        $sink('status', $msg[0]);
        foreach ($msg[1] as $name => $value) {
            $sink('header', $name, $value);
        }
        $sink('body', $msg[2]);
        return $msg[0];
    };
    $p = (string)($req['p'] ?? '');
    $method = strtoupper((string)($req['method'] ?? ''));
    $kind = str_starts_with($p, '/api/') ? 'json' : 'html';
    if (!in_array($method, ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE'], true)) {
        return $send(psd_message(405, $kind, 'Method not allowed'));
    }
    if (!psd_path_ok($p)) {
        return $send(psd_message(400, $kind, 'Path not allowed'));
    }
    $read = $method === 'GET' || $method === 'HEAD';
    if (($req['fetch_site'] ?? '') === 'cross-site') {
        return $send(psd_message(403, $kind, 'Cross-site request refused'));
    }
    if (!$read) {
        // Unraid checks only POST; DELETE, PUT and PATCH would pass unchecked, so the token is required for all of them.
        $sent = is_string($req['csrf'] ?? null) ? $req['csrf'] : null;
        if (!psu_csrf_ok($sent, psu_csrf_expected())) {
            return $send(psd_message(403, $kind, 'CSRF token missing or wrong'));
        }
    }
    $target = psd_target();
    if ($target === null) {
        return $send(psd_message(503, $kind, 'Polyseat is not running - start a play session'));
    }

    $path = explode('?', $p, 2)[0];
    $stream = $path === '/api/events';
    $rewrite = $path === '/' && $method === 'GET';
    $upload = $method === 'PUT' && ($req['upload'] ?? '') === '1';
    $headers = ['Expect:'];
    $cookie = $req['session'] ?? '';
    if (is_string($cookie) && preg_match('~^[a-zA-Z0-9:._-]{1,256}$~D', $cookie)) {
        $headers[] = 'Cookie: polyseat_session=' . $cookie;
    }
    foreach (['Accept' => 'accept', 'Content-Type' => 'content_type', 'Last-Event-ID' => 'last_event_id'] as $name => $key) {
        $value = (string)($req[$key] ?? '');
        if ($value !== '' && preg_match('~^[\x20-\x7e]{1,300}$~D', $value) === 1) {
            $headers[] = $name . ': ' . $value;
        }
    }
    $ch = curl_init($target['base'] . $p);
    $opts = [
        CURLOPT_CUSTOMREQUEST => $upload ? 'POST' : $method, CURLOPT_HTTPHEADER => $headers, CURLOPT_CONNECTTIMEOUT => 3,
        CURLOPT_TIMEOUT => $stream || $upload ? PSD_STREAM_SECONDS : ($read ? 120 : 600), CURLOPT_FOLLOWLOCATION => false, CURLOPT_NOSIGNAL => true, CURLOPT_PROXY => '',
        CURLOPT_PROTOCOLS => CURLPROTO_HTTP | CURLPROTO_HTTPS, CURLOPT_ENCODING => '',
    ];
    if ($method === 'HEAD') {
        $opts[CURLOPT_NOBODY] = true;
    }
    if (str_starts_with($target['base'], 'https://')) {
        $opts[CURLOPT_CAINFO] = $target['cainfo'];
        $opts[CURLOPT_SSL_VERIFYPEER] = true;
        $opts[CURLOPT_SSL_VERIFYHOST] = 2;
    }
    if (!$read && is_resource($req['input'] ?? null) && (int)($req['length'] ?? 0) > 0) {
        $input = $req['input'];
        $opts[CURLOPT_UPLOAD] = true;
        $opts[CURLOPT_INFILESIZE] = (int)$req['length'];
        $opts[CURLOPT_READFUNCTION] = fn($c, $fd, $len) => (string)fread($input, $len);
    }

    $status = 0;
    $out = [];
    $buffer = '';
    $started = false;
    $aborted = false;
    $begin = function () use (&$started, &$status, &$out, $sink): void {
        if ($started) {
            return;
        }
        $started = true;
        $sink('status', $status);
        foreach ($out as $name => $value) {
            $sink('header', $name, $value);
        }
    };
    $opts[CURLOPT_HEADERFUNCTION] = function ($c, string $line) use (&$status, &$out, $path): int {
        $line = rtrim($line, "\r\n");
        if (str_starts_with($line, 'HTTP/')) {
            $parts = explode(' ', $line);
            $status = (int)($parts[1] ?? 0);
            $out = [];
        } elseif (str_contains($line, ':')) {
            [$name, $value] = array_map('trim', explode(':', $line, 2));
            if (strcasecmp($name, 'Set-Cookie') === 0 && in_array($path, ['/api/login', '/api/setup', '/api/logout', '/api/password'], true)
                && preg_match('~^polyseat_session=([a-zA-Z0-9:._-]{0,256});~D', $value, $m)) {
                $out['Set-Cookie'] = PSD_COOKIE . '=' . $m[1] . '; Path=' . PSD_PROXY_URL . '; Secure; HttpOnly; SameSite=Strict'
                    . ($m[1] === '' ? '; Max-Age=0' : '');
            }
            foreach (['Content-Type', 'Content-Disposition', 'Cache-Control', 'ETag', 'Last-Modified'] as $ok) {
                if (strcasecmp($name, $ok) === 0 && preg_match('~^[\x20-\x7e]*$~D', $value) === 1) {
                    $out[$ok] = $value;
                }
            }
        }
        return strlen($line) + 2;
    };
    $opts[CURLOPT_WRITEFUNCTION] = function ($c, string $chunk) use (&$buffer, &$aborted, $sink, $begin, $rewrite, &$status): int {
        if ($rewrite && $status === 200) {
            $buffer .= $chunk;
            return strlen($chunk);
        }
        $begin();
        if ($sink('body', $chunk) === false) {
            $aborted = true;
            return 0;
        }
        return strlen($chunk);
    };
    curl_setopt_array($ch, $opts);
    curl_exec($ch);
    $errno = curl_errno($ch);
    curl_close($ch);
    if ($aborted || ($stream && $started && $errno === 28)) {
        return $status;
    }
    if ($errno !== 0 && !$started) {
        return $send($errno === 7 ? psd_message(503, $kind, 'Polyseat is not running - start a play session')
                                  : psd_message(502, $kind, 'Polyseat did not answer'));
    }
    if ($rewrite && $status === 200) {
        $page = psd_rewrite_index($buffer, (string)psu_csrf_expected());
        if ($page === null) {
            return $send(psd_message(502, $kind, 'Polyseat serves a page this proxy does not know'));
        }
        $out['Content-Type'] = 'text/html; charset=utf-8';
        $out['Cache-Control'] = 'no-store';
        unset($out['ETag'], $out['Last-Modified']);
        $out['X-Frame-Options'] = 'SAMEORIGIN';
        $begin();
        $sink('body', $page);
        return $status;
    }
    $begin();
    return $status;
}

/** The web entry point: reads the request, streams the answer. */
function psd_main(): void
{
    $in = static fn(string $k): string => (string)($_SERVER[$k] ?? '');
    $req = [
        'session' => $_COOKIE[PSD_COOKIE] ?? '', 'upload' => $in('HTTP_X_POLYSEAT_UPLOAD'),
        'method' => $in('REQUEST_METHOD'), 'p' => is_string($_GET['p'] ?? null) ? $_GET['p'] : '',
        'csrf' => $in('HTTP_X_POLYSEAT_CSRF') ?: null, 'fetch_site' => $in('HTTP_SEC_FETCH_SITE'),
        'content_type' => $in('CONTENT_TYPE'), 'accept' => $in('HTTP_ACCEPT'), 'last_event_id' => $in('HTTP_LAST_EVENT_ID'),
        'length' => (int)$in('CONTENT_LENGTH'), 'input' => @fopen('php://input', 'rb'),
    ];
    set_time_limit(0);
    ignore_user_abort(true);
    @ini_set('zlib.output_compression', '0');
    while (ob_get_level() > 0) {
        @ob_end_clean();
    }
    $sink = function (string $what, $a = null, $b = null) {
        if ($what === 'status') {
            http_response_code((int)$a);
            header('X-Accel-Buffering: no');
            header('X-Content-Type-Options: nosniff');
        } elseif ($what === 'header') {
            header($a . ': ' . $b);
        } else {
            echo $a;
            flush();
            return !connection_aborted();
        }
        return true;
    };
    try {
        psd_proxy($req, $sink);
    } catch (Throwable $e) {
        error_log('polyseat-unraid polyseatd proxy: ' . $e->getMessage());
        if (!headers_sent()) {
            http_response_code(500);
        }
    }
}

if (!defined('PSD_NO_MAIN')) {
    psd_main();
}
