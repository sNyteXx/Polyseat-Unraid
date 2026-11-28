<?php
declare(strict_types=1);
/* Exercise the proxy and its web entry point against a local HTTP fixture. */

$dir = (string)getenv('PSU_TEST_DIR');
const CSRF = 'TOKEN1234567890';

function free_port(): int
{
    $s = stream_socket_server('tcp://127.0.0.1:0', $errno, $errstr);
    $port = (int)explode(':', (string)stream_socket_get_name($s, false))[1];
    fclose($s);
    return $port;
}
function serve(string $router, int $port, array $env): mixed
{
    $p = proc_open([PHP_BINARY, '-S', "127.0.0.1:$port", $router], [0 => ['file', '/dev/null', 'r'], 1 => ['file', '/dev/null', 'w'], 2 => ['file', '/dev/null', 'w']],
        $pipes, null, $env + ['PHP_CLI_SERVER_WORKERS' => '4', 'PATH' => (string)getenv('PATH')]);
    for ($i = 0; $i < 100; $i++) {
        $c = @fsockopen('127.0.0.1', $port, $en, $es, 0.1);
        if ($c) { fclose($c); return $p; }
        usleep(50000);
    }
    throw new RuntimeException('server did not start');
}
function upstream_log(): array
{
    global $dir;
    $f = $dir . '/upstream.jsonl';
    return is_file($f) ? array_map(fn($l) => json_decode($l, true), array_filter(explode("\n", (string)file_get_contents($f)))) : [];
}

$upPort = free_port();
$proxyPort = free_port();
file_put_contents($dir . '/var.ini', "csrf_token=\"" . CSRF . "\"\n");
is_dir($dir . '/run') || mkdir($dir . '/run');
$env = ['PSU_TEST_DIR' => $dir, 'PSD_UPSTREAM_PORT' => (string)$upPort];
$procs = [serve(__DIR__ . '/fake_polyseatd.php', $upPort, $env), serve(__DIR__ . '/proxy_router.php', $proxyPort, $env)];
register_shutdown_function(function () use ($procs) { foreach ($procs as $p) { proc_terminate($p); } });
file_put_contents($dir . '/run/polyseatd.json', json_encode(['listen' => '192.168.178.24:47800', 'state_dir' => $dir . '/state']));

define('PSU_VAR_INI', $dir . '/var.ini');
define('PSD_RUN_FILE', $dir . '/run/polyseatd.json');
define('PSD_BASE_OVERRIDE', "http://127.0.0.1:$upPort");
define('PSD_NO_MAIN', true);
require __DIR__ . '/../../plugin/src/emhttp/include/polyseatd.php';

$failures = 0;
function t(string $name, callable $fn): void
{
    global $failures;
    try { $fn(); echo "ok $name\n"; } catch (Throwable $e) { $failures++; echo "FAIL $name: " . $e->getMessage() . "\n"; }
}
function eq($a, $b, string $msg = ''): void
{
    if ($a !== $b) { throw new RuntimeException($msg . ' expected ' . var_export($b, true) . ' got ' . var_export($a, true)); }
}
function ok($cond, string $msg = ''): void { if (!$cond) { throw new RuntimeException($msg ?: 'assertion failed'); } }

/** @return array{0:int,1:array<string,string>,2:string} */
function call(array $req, ?callable $stop = null): array
{
    $status = 0; $headers = []; $body = '';
    psd_proxy($req + ['method' => 'GET'], function (string $what, $a = null, $b = null) use (&$status, &$headers, &$body, $stop) {
        if ($what === 'status') { $status = $a; } elseif ($what === 'header') { $headers[$a] = $b; } else { $body .= $a; return $stop ? $stop($body) : true; }
        return true;
    });
    return [$status, $headers, $body];
}

t('path allowlist', function () {
    foreach (['/', '/app.js', '/style.css', '/api/state', '/api/library/12?x=1', '/api/library/Foo..Bar', '/api/seats/seat1/software/search?q=a..b'] as $p) { ok(psd_path_ok($p), $p); }
    foreach (['', 'api/state', '/index.html', '/api/', '/api', '/../etc/passwd', '/api/../x', '/api/./x', '/api/%2e%2e/x', '/api/%2E%2e/x', '/api/a%5cb',
              '//evil.example/api/x', 'http://evil.example/', '/api/x y', "/api/x\r\nSet-Cookie: a=b", '/api/x#f', '/api/a\\b', '/api//x',
              '/app.js/', '/style.css/x', '/x/api/y', '/api/http://h', str_repeat('/a', 2000)] as $p) { ok(!psd_path_ok($p), $p); }
});

t('target needs a running session config', function () use ($dir) {
    ok(psd_target() !== null);
    rename($dir . '/run/polyseatd.json', $dir . '/run/x');
    eq(psd_target(), null);
    file_put_contents($dir . '/run/polyseatd.json', json_encode(['listen' => 'evil:1', 'state_dir' => $dir . '/state']));
    eq(psd_target(), null);
    file_put_contents($dir . '/run/polyseatd.json', json_encode(['listen' => '10.0.0.1:47800', 'state_dir' => '/a/../b']));
    eq(psd_target(), null);
    file_put_contents($dir . '/run/polyseatd.json', json_encode(['listen' => '192.168.178.24:47800', 'state_dir' => $dir . '/state']));
    $t = psd_target();
    eq($t['cainfo'], $dir . '/state/tls/cert.pem');
});

t('index is rewritten and the shim comes before app.js', function () {
    [$st, $h, $b] = call(['p' => '/', 'accept' => 'text/html']);
    eq($st, 200);
    ok(str_starts_with($h['Content-Type'], 'text/html'));
    ok(!str_contains($b, 'href="/style.css"') && !str_contains($b, 'src="/app.js"'));
    ok(str_contains($b, 'href="/plugins/polyseat-unraid/include/polyseatd.php?p=%2Fstyle.css"'));
    $app = strpos($b, 'src="/plugins/polyseat-unraid/include/polyseatd.php?p=%2Fapp.js"');
    $shim = strpos($b, 'window.fetch = function');
    ok($app !== false && $shim !== false && $shim < $app, 'shim first');
    ok(str_contains($b, '"' . CSRF . '"'), 'csrf token in the shim');
    ok(str_contains($b, "'/api/'") || str_contains($b, "indexOf('/api/')"), 'wraps /api/');
    ok(str_contains($b, 'window.EventSource'));
    ok(!isset($h['Set-Cookie']) && !isset($h['X-Daemon-Secret']), 'upstream headers stay behind');
    ok(!str_contains($b, str_repeat('A', 20)));
});

t('static files pass through unchanged', function () {
    [$st, $h, $b] = call(['p' => '/app.js']);
    eq([$st, $b], [200, 'api("GET", "/api/state");']);
    ok(str_starts_with($h['Content-Type'], 'text/javascript'));
    [$st, , $b] = call(['p' => '/style.css']);
    eq([$st, $b], [200, 'body{color:red}']);
});

t('reads need no csrf, writes need it for every method', function () {
    $before = count(upstream_log());
    [$st, , $b] = call(['p' => '/api/state?x=1']);
    eq($st, 200);
    eq(json_decode($b, true)['query'], 'x=1');
    foreach (['POST', 'PUT', 'PATCH', 'DELETE'] as $m) {
        foreach ([null, '', 'wrong-token'] as $token) {
            [$st, , $b] = call(['method' => $m, 'p' => '/api/echo', 'csrf' => $token]);
            eq($st, 403, "$m " . var_export($token, true));
            ok(str_contains($b, 'CSRF'));
        }
    }
    eq(count(upstream_log()), $before + 1, 'refused writes never reach the daemon');
    foreach (['POST', 'PUT', 'PATCH', 'DELETE'] as $m) {
        $in = fopen('php://memory', 'w+'); fwrite($in, '{"a":1}'); rewind($in);
        [$st, , $b] = call(['method' => $m, 'p' => '/api/echo', 'csrf' => CSRF, 'content_type' => 'application/json', 'input' => $in, 'length' => 7]);
        eq($st, 200, $m);
        $j = json_decode($b, true);
        eq([$j['method'], $j['body']], [$m, '{"a":1}']);
    }
});

t('bad requests are refused before anything is sent', function () {
    $before = count(upstream_log());
    eq(call(['p' => '/api/../x'])[0], 400);
    eq(call(['p' => '/etc/passwd'])[0], 400);
    eq(call(['p' => '/api/state', 'method' => 'TRACE'])[0], 405);
    eq(call(['p' => '/api/state', 'method' => 'OPTIONS'])[0], 405);
    eq(call(['p' => '/api/state', 'fetch_site' => 'cross-site'])[0], 403);
    eq(call(['p' => '/api/state', 'fetch_site' => 'same-origin'])[0], 200);
    eq(count(upstream_log()), $before + 1);
});

t('only the scoped daemon session is forwarded', function () {
    call(['p' => '/api/state', 'session' => 'test-session']);
    $log = upstream_log();
    eq(end($log)['headers']['Cookie'], 'polyseat_session=test-session');
    [$status, $headers] = call(['p' => '/api/login', 'method' => 'POST', 'csrf' => CSRF]);
    eq($status, 200);
    eq($headers['Set-Cookie'], 'incus_seats_session=test-session; Path=' . PSD_PROXY_URL . '; Secure; HttpOnly; SameSite=Strict');
    [$status, $headers] = call(['p' => '/api/logout', 'method' => 'POST', 'csrf' => CSRF]);
    eq($status, 200);
    eq($headers['Set-Cookie'], 'incus_seats_session=; Path=' . PSD_PROXY_URL . '; Secure; HttpOnly; SameSite=Strict; Max-Age=0');
});

t('an upstream error status and body come back as they are', function () {
    [$st, $h, $b] = call(['p' => '/api/missing']);
    eq([$st, $b], [404, '{"error":"nope"}']);
    ok(str_starts_with($h['Content-Type'], 'application/json'));
});

t('event stream is relayed chunk by chunk and ends when the sink says so', function () {
    [$st, $h, $b] = call(['p' => '/api/events', 'accept' => 'text/event-stream']);
    eq($st, 200);
    ok(str_starts_with($h['Content-Type'], 'text/event-stream'));
    ok(str_contains($b, 'event: hello') && str_contains($b, 'event: change'));
    [, , $b] = call(['p' => '/api/events'], fn($body) => !str_contains($body, 'hello'));
    ok(str_contains($b, 'hello') && !str_contains($b, 'change'), 'stopped after the first event');
});

t('upload PUT preserves multipart data on its way to the POST endpoint', function () {
    $data = "--B\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\n\r\nFILEDATA\r\n--B--\r\n";
    $in = fopen('php://memory', 'w+'); fwrite($in, $data); rewind($in);
    [$st] = call(['method' => 'PUT', 'upload' => '1', 'p' => '/api/seats/seat1/files', 'csrf' => CSRF,
                  'length' => strlen($data), 'input' => $in, 'content_type' => 'multipart/form-data; boundary=B']);
    eq($st, 200);
    $log = upstream_log(); $row = end($log);
    eq($row['method'], 'POST');
    eq($row['files'], ['file' => ['name' => 'a.txt', 'size' => 8]]);
});

t('without a session the answer is a clear message', function () use ($dir) {
    rename($dir . '/run/polyseatd.json', $dir . '/run/off');
    [$st, $h, $b] = call(['p' => '/api/state']);
    eq($st, 503);
    ok(str_starts_with($h['Content-Type'], 'application/json'));
    eq(json_decode($b, true), ['ok' => false, 'error' => 'Polyseat is not running - start a play session']);
    [$st, $h, $b] = call(['p' => '/']);
    eq($st, 503);
    ok(str_starts_with($h['Content-Type'], 'text/html') && str_contains($b, 'Polyseat is not running - start a play session'));
    rename($dir . '/run/off', $dir . '/run/polyseatd.json');
});

t('a daemon that refuses the connection is also "not running"', function () {
    $closed = free_port();
    $code = <<<'PHP'
        define('PSU_VAR_INI', getenv('PSU_TEST_DIR') . '/var.ini');
        define('PSD_RUN_FILE', getenv('PSU_TEST_DIR') . '/run/polyseatd.json');
        define('PSD_BASE_OVERRIDE', 'http://127.0.0.1:' . getenv('CLOSED_PORT'));
        define('PSD_NO_MAIN', true);
        require getenv('PSD_FILE');
        $out = [];
        psd_proxy(['method' => 'GET', 'p' => '/api/state'], function ($w, $a = null) use (&$out) { $out[$w] = $a; return true; });
        echo json_encode($out);
        PHP;
    $r = shell_exec('CLOSED_PORT=' . $closed . ' PSD_FILE=' . escapeshellarg(__DIR__ . '/../../plugin/src/emhttp/include/polyseatd.php')
        . ' PSU_TEST_DIR=' . escapeshellarg($GLOBALS['dir']) . ' ' . escapeshellarg(PHP_BINARY) . ' -r ' . escapeshellarg($code));
    $j = json_decode((string)$r, true);
    eq($j['status'], 503);
    ok(str_contains($j['body'], 'not running'));
});

t('end to end through the web entry point: index, csrf, streaming', function () use ($proxyPort, $dir) {
    $get = function (string $path, array $opts = []) use ($proxyPort) {
        $ch = curl_init("http://127.0.0.1:$proxyPort/plugins/polyseat-unraid/include/polyseatd.php?p=" . rawurlencode($path));
        curl_setopt_array($ch, $opts + [CURLOPT_RETURNTRANSFER => true, CURLOPT_HEADER => true, CURLOPT_TIMEOUT => 20]);
        $raw = (string)curl_exec($ch);
        $code = curl_getinfo($ch, CURLINFO_RESPONSE_CODE);
        $hs = curl_getinfo($ch, CURLINFO_HEADER_SIZE);
        curl_close($ch);
        return [$code, substr($raw, 0, $hs), substr($raw, $hs)];
    };
    [$code, $h, $b] = $get('/');
    eq($code, 200);
    ok(str_contains($b, 'polyseatd.php?p=%2Fapp.js') && !stripos($h, 'set-cookie'), $h);
    [$code] = $get('/api/state', [CURLOPT_CUSTOMREQUEST => 'POST']);
    eq($code, 403);
    [$code] = $get('/api/state', [CURLOPT_CUSTOMREQUEST => 'DELETE', CURLOPT_HTTPHEADER => ['X-Polyseat-CSRF: wrong']]);
    eq($code, 403);
    [$code, , $b] = $get('/api/echo', [CURLOPT_CUSTOMREQUEST => 'PUT', CURLOPT_HTTPHEADER => ['X-Polyseat-CSRF: ' . CSRF, 'Content-Type: application/json'],
                                          CURLOPT_POSTFIELDS => '{"z":2}']);
    eq($code, 200);
    eq(json_decode($b, true)['body'], '{"z":2}');
    [$code, , $b] = $get('/etc/passwd');
    eq($code, 400);
    // the first event must arrive long before the stream ends
    $t0 = microtime(true); $first = null;
    $ch = curl_init("http://127.0.0.1:$proxyPort/plugins/polyseat-unraid/include/polyseatd.php?p=" . rawurlencode('/api/events'));
    curl_setopt_array($ch, [CURLOPT_TIMEOUT => 20, CURLOPT_WRITEFUNCTION => function ($c, $d) use (&$first, $t0) {
        $first ??= microtime(true) - $t0; return strlen($d);
    }]);
    curl_exec($ch);
    $total = microtime(true) - $t0;
    curl_close($ch);
    ok($first !== null && $first < 0.5 && $total >= 0.65, "first {$first}s total {$total}s");
});

echo $failures === 0 ? "ALL PASSED\n" : "$failures FAILED\n";
exit($failures === 0 ? 0 : 1);
