<?php
declare(strict_types=1);
/*
 * Polyseat for Unraid - WebUI library. WIP / DO NOT USE.
 *
 * No output and no side effects at include time. The WebUI never builds a shell command:
 * it calls polyseatctl through proc_open() with an argument array that must pass the
 * allowlist below, and every state-changing request needs a same-origin POST, a CSRF token
 * (fail-closed), an action-specific confirmation where destructive, and the controller's own
 * release gate. No listener is opened; pages are served by Unraid's authenticated emhttp.
 * One thing has an address of its own, by the owner's switch only: the phone board (docs/board.md), a program that the
 * controller starts. It listens on one port of this server's LAN address and decides by itself which device gets in.
 */

const PSU_PLUGIN_DIR = '/usr/local/emhttp/plugins/polyseat-unraid';

function psu_ctl_path(): string { return defined('PSU_CTL') ? PSU_CTL : PSU_PLUGIN_DIR . '/scripts/polyseatctl'; }
function psu_schema_path(): string { return defined('PSU_SCHEMA') ? PSU_SCHEMA : PSU_PLUGIN_DIR . '/schema.json'; }
function psu_var_ini_path(): string { return defined('PSU_VAR_INI') ? PSU_VAR_INI : '/var/local/emhttp/var.ini'; }

/* ---------------------------------------------------------------- output ---- */

/** Scalar-only string conversion for request data: arrays and objects become ''. */
function psu_str($value): string
{
    return is_string($value) || is_int($value) ? (string)$value : '';
}

function psu_e($value): string
{
    return htmlspecialchars((string)$value, ENT_QUOTES | ENT_SUBSTITUTE, 'UTF-8');
}

/** JSON that is safe inside an inline <script> (no </script>, no quote breakouts). */
function psu_json_inline($value): string
{
    return (string)json_encode($value, JSON_HEX_TAG | JSON_HEX_AMP | JSON_HEX_APOS | JSON_HEX_QUOT | JSON_UNESCAPED_SLASHES);
}

function psu_asset(string $relative): string
{
    $file = (defined('PSU_ASSET_DIR') ? PSU_ASSET_DIR : PSU_PLUGIN_DIR) . '/' . $relative;
    $version = is_file($file) ? (string)hash_file('crc32b', $file) : '0';
    return '/plugins/polyseat-unraid/' . $relative . '?v=' . rawurlencode($version);
}

/** @return array{name:string,light:bool} theme from Unraid's display settings, whitelisted. */
function psu_theme(array $display): array
{
    $name = strtolower((string)($display['theme'] ?? 'black'));
    if (!in_array($name, ['black', 'white', 'azure', 'gray'], true)) {
        $name = 'black';
    }
    return ['name' => $name, 'light' => in_array($name, ['white', 'azure'], true)];
}

/* ---------------------------------------------------------------- schema ---- */

function psu_schema(): array
{
    static $cache = [];
    $path = psu_schema_path();
    if (!isset($cache[$path])) {
        $data = json_decode((string)@file_get_contents($path), true);
        if (!is_array($data) || $data === []) {
            throw new RuntimeException('settings schema unavailable');
        }
        $cache[$path] = $data;
    }
    return $cache[$path];
}

/** Mirrors polyseatctl's schema_validate (same schema.json). */
function psu_validate_setting(string $key, string $value): bool
{
    $schema = psu_schema();
    if (!isset($schema[$key])) {
        return false;
    }
    $rule = $schema[$key];
    switch ($rule['type'] ?? '') {
        case 'enum':
            return in_array($value, $rule['values'], true);
        case 'int':
            return preg_match('/^[0-9]{1,10}$/D', $value) === 1
                && (int)$value >= $rule['min'] && (int)$value <= $rule['max'];
        case 'path':
        case 'string':
            return $value === '' || preg_match('~' . $rule['pattern'] . '~D', $value) === 1;
    }
    return false;
}

/* ------------------------------------------------------------ request auth ---- */

function psu_csrf_expected(): ?string
{
    $text = @file_get_contents(psu_var_ini_path());
    if ($text !== false && preg_match('/^csrf_token="?([A-Za-z0-9]{8,128})"?\s*$/m', $text, $m) === 1) {
        return $m[1];
    }
    return null;
}

/** Fail-closed: a missing token on either side is a rejection. */
function psu_csrf_ok(?string $submitted, ?string $expected): bool
{
    return is_string($submitted) && $submitted !== '' && is_string($expected) && $expected !== ''
        && hash_equals($expected, $submitted);
}

/** Same-origin check; without Origin and Referer the request is rejected. */
function psu_origin_ok(array $server): bool
{
    $host = strtolower((string)($server['HTTP_HOST'] ?? ''));
    if ($host === '') {
        return false;
    }
    foreach (['HTTP_ORIGIN', 'HTTP_REFERER'] as $header) {
        if (!empty($server[$header])) {
            $parts = parse_url((string)$server[$header]);
            if (!is_array($parts) || empty($parts['host'])) {
                return false;
            }
            $origin = strtolower($parts['host']) . (isset($parts['port']) ? ':' . $parts['port'] : '');
            return hash_equals($host, $origin);
        }
    }
    return false;
}

/* ------------------------------------------------------- controller calls ---- */

const PSU_READ_COMMANDS = ['status', 'metrics', 'list', 'config-get', 'logs', 'diagnose', 'preflight', 'health', 'verify',
                           'polyseatd-status', 'play-status', 'workloads-status', 'incus-overview', 'board-status'];
const PSU_WRITE_COMMANDS = ['start', 'stop', 'restart', 'activate', 'rollback', 'recover', 'config-set', 'config-reset',
                            'play-start', 'play-stop', 'play-recover', 'workloads-start', 'workloads-stop',
                            'workloads-instance-start', 'workloads-instance-stop',
                            'play-extend', 'board-on', 'board-off', 'board-invite', 'board-disconnect'];
/** By how many minutes the play card can move the end of a session. The console may take any number from 1 to 720. */
const PSU_EXTEND_MINUTES = ['30', '60', '120'];

/** Allowlist for every argument vector the WebUI may ever pass to polyseatctl. */
function psu_ctl_args_ok(array $args): bool
{
    if ($args === [] || !array_is_list($args)) {
        return false;
    }
    foreach ($args as $arg) {
        if (!is_string($arg) || $arg === '' || strlen($arg) > 300 || preg_match('/[\x00-\x1f\x7f]/', $arg)) {
            return false;
        }
    }
    $cmd = $args[0];
    $rest = array_slice($args, 1);
    switch ($cmd) {
        case 'status':
            return $rest === [] || $rest === ['--json'];
        case 'metrics': case 'list': case 'config-get': case 'diagnose': case 'preflight': case 'health':
        case 'polyseatd-status': case 'play-status': case 'workloads-status': case 'incus-overview':
        case 'start': case 'stop': case 'restart': case 'config-reset':
        case 'play-stop': case 'play-recover': // no --approve and no --wait from the web: the controller writes its own approval
        case 'workloads-start': case 'workloads-stop': // no --boot, --wait or --approve either; workloads-recover is console-only
            return $rest === [];
        case 'board-status': case 'board-on': case 'board-off': case 'board-invite': // board-on finds a free port by itself; board-on PORT is console-only
            return $rest === [];
        case 'board-disconnect':
            return count($rest) === 1 && preg_match('/^[0-9a-f]{12}$/D', $rest[0]) === 1;
        case 'play-extend':
            return count($rest) === 1 && in_array($rest[0], PSU_EXTEND_MINUTES, true);
        case 'play-start':
            return $rest === [] || $rest === ['--intel'];
        case 'workloads-instance-start': case 'workloads-instance-stop': // exactly one container name; the controller checks it against WORKLOADS_INSTANCES
            return count($rest) === 1 && preg_match('/^[a-z0-9][a-z0-9-]{0,62}$/D', $rest[0]) === 1;
        case 'verify':
            return $rest === [] || (count($rest) === 1 && preg_match('/^[0-9a-f]{64}$/D', $rest[0]) === 1);
        case 'logs':
            return count($rest) === 2 && in_array($rest[0], ['controller', 'incusd', 'workloads', 'board'], true)
                && preg_match('/^[0-9]{1,3}$/D', $rest[1]) === 1 && (int)$rest[1] >= 1 && (int)$rest[1] <= 500;
        case 'activate':
            return count($rest) === 2 && preg_match('/^[0-9a-f]{64}$/D', $rest[0]) === 1 && $rest[1] === '--approve';
        case 'rollback': case 'recover':
            return $rest === ['--approve'];
        case 'config-set':
            if ($rest === []) {
                return false;
            }
            foreach ($rest as $pair) {
                if (preg_match('/^([A-Z_]+)=(.*)$/Ds', $pair, $m) !== 1 || !psu_validate_setting($m[1], $m[2])) {
                    return false;
                }
            }
            return true;
    }
    return false;
}

/**
 * What the Polyseat card may show of the controller's polyseatd-status file: a validated LAN address, whether the
 * daemon is alive, the seats' names and states, and when the play approval ends. Everything else is dropped.
 */
function psu_play_view(array $status): array
{
    $url = $status['url'] ?? null;
    $seats = null;
    if (is_array($status['seats'] ?? null)) {
        $seats = [];
        foreach (array_slice($status['seats'], 0, 64) as $seat) {
            if (is_array($seat) && is_string($seat['name'] ?? null) && is_string($seat['status'] ?? null)
                && preg_match('/^[a-z0-9][a-z0-9-]{0,62}$/D', $seat['name']) === 1
                && preg_match('/^[A-Za-z]{1,16}$/D', $seat['status']) === 1) {
                $seats[] = ['name' => $seat['name'], 'status' => $seat['status']];
            }
        }
    }
    return [
        'url' => is_string($url) && preg_match('~^https://[0-9]{1,3}(?:\.[0-9]{1,3}){3}:[0-9]{1,5}$~D', $url) === 1 ? $url : '',
        'alive' => ($status['alive'] ?? false) === true,
        'seats' => $seats,
        'expires_at' => is_int($status['expires_at'] ?? null) ? $status['expires_at'] : null,
    ] + (in_array($status['gpu_mode'] ?? '', ['intel', 'nvidia'], true) ? ['gpu_mode' => $status['gpu_mode']] : []);
}

/**
 * What the Polyseat card may know of the controller's play state (polyseatd-status prints one JSON line with a "state" and
 * exits 0 only while a session runs). A controller that predates the state prints nothing on exit 2: that is "idle".
 *
 * @return array{state:string,reason:?string,last_end:?array,status:?array}|null null = the controller could not be asked
 */
function psu_play_state(array $result): ?array
{
    $json = json_decode($result['out'], true);
    $json = is_array($json) ? $json : null;
    if ($result['code'] === 0) {
        return $json === null ? null : ['state' => 'running', 'reason' => null, 'last_end' => null, 'status' => $json];
    }
    if ($result['code'] !== 2) {
        return null;
    }
    $state = is_string($json['state'] ?? null) ? $json['state'] : 'idle';
    if (!in_array($state, ['idle', 'busy', 'needs-recovery'], true)) {
        return null;
    }
    $reason = null;
    if ($state === 'needs-recovery') {
        $r = $json['reason'] ?? null;
        $reason = is_string($r) && preg_match('/^[a-z][a-z0-9-]{0,63}$/D', $r) === 1 ? $r : 'unknown';
    }
    $end = $json['last_end'] ?? null;
    $lastEnd = null;
    if (is_array($end) && is_string($end['reason'] ?? null) && preg_match('/^[a-z][a-z0-9-]{0,63}$/D', $end['reason']) === 1
        && is_bool($end['clean'] ?? null) && is_int($end['ended_at'] ?? null)) {
        $lastEnd = ['reason' => $end['reason'], 'clean' => $end['clean'], 'recovered' => ($end['recovered'] ?? false) === true,
                    'ended_at' => $end['ended_at']];
    }
    return ['state' => $state, 'reason' => $reason, 'last_end' => $lastEnd, 'status' => null];
}

/**
 * What the Workloads card may show of workloads-status: the daemon's state, whether it starts at array start, whether the
 * policy holds (and the first violations, as text), and each instance's name, state and IPv4 addresses. Everything else
 * is dropped.
 */
function psu_workloads_view(array $status): array
{
    $states = ['stopped', 'starting', 'running', 'degraded', 'stopping', 'failed', 'orphaned'];
    $state = is_string($status['state'] ?? null) && in_array($status['state'], $states, true) ? $status['state'] : 'stopped';
    $instances = [];
    if (is_array($status['instances'] ?? null)) {
        foreach (array_slice($status['instances'], 0, 32) as $inst) {
            if (!is_array($inst) || !is_string($inst['name'] ?? null) || !is_string($inst['status'] ?? null)
                || preg_match('/^[a-z0-9][a-z0-9-]{0,62}$/D', $inst['name']) !== 1
                || preg_match('/^[A-Za-z]{1,16}$/D', $inst['status']) !== 1) {
                continue;
            }
            $ips = [];
            foreach (array_slice(is_array($inst['ips'] ?? null) ? $inst['ips'] : [], 0, 8) as $ip) {
                if (is_string($ip) && preg_match('/^[0-9]{1,3}(?:\.[0-9]{1,3}){3}$/D', $ip) === 1) {
                    $ips[] = $ip;
                }
            }
            $instances[] = ['name' => $inst['name'], 'status' => $inst['status'], 'ips' => $ips,
                            'autostart' => ($inst['autostart'] ?? '') === 'true'];
        }
    }
    $violations = [];
    if (is_array($status['policy']['violations'] ?? null)) {
        foreach (array_slice($status['policy']['violations'], 0, 5) as $text) {
            if (is_string($text)) {
                $violations[] = substr(preg_replace('/[^\x20-\x7e]/', '?', $text) ?? '', 0, 200);
            }
        }
    }
    return [
        'state' => $state,
        'enabled' => ($status['enabled'] ?? false) === true,
        'policy_ok' => ($status['policy']['ok'] ?? true) !== false,
        'violations' => $violations,
        'instances' => $instances,
        'clean_stop' => is_bool($status['clean_stop_recorded'] ?? null) ? $status['clean_stop_recorded'] : null,
        'note' => substr(preg_replace('/[^\x20-\x7e]/', '?', is_string($status['note'] ?? null) ? $status['note'] : '') ?? '', 0, 120),
        'updated' => is_int($status['updated'] ?? null) ? $status['updated'] : null,
    ];
}

/** One line of the controller's text for the page: printable ASCII only, bounded. */
function psu_board_text($value, int $max): string
{
    return is_string($value) ? substr(preg_replace('/[^\x20-\x7e]/', '?', $value) ?? '', 0, $max) : '';
}

/**
 * The name somebody gave a device, in any language: without control characters and without the marks that turn the direction
 * of the text around them, at most 40 characters. It is text and nothing else; the page never makes markup of it.
 */
function psu_board_name($value): string
{
    $name = is_string($value) ? preg_replace('/[\p{Cc}\x{2028}\x{2029}\x{202a}-\x{202e}\x{2066}-\x{2069}]/u', '', $value) : '';
    return preg_match('/^.{0,40}/us', $name ?? '', $m) === 1 ? $m[0] : '';
}

/**
 * An address of the board that the page may make a link of: https, a host of letters, digits, dots and hyphens, a port, and
 * nothing behind it but the code of an invitation. Anything else is ''.
 */
function psu_board_url($value, string $code = ''): string
{
    $good = is_string($value) && preg_match('~^https://[A-Za-z0-9.-]{1,253}:([1-9][0-9]{3,4})/(.*)$~D', $value, $m) === 1
        && (int)$m[1] >= 1024 && (int)$m[1] <= 65535 && $m[2] === ($code === '' ? '' : '#' . $code);
    return $good ? $value : '';
}

/**
 * What the Phone board card may show of board-status: whether the owner turned it on, whether it runs, its address and whether
 * browsers trust the certificate there (null = unknown), the version, one sentence about what is wrong, and the connected
 * devices. Every other field is dropped, and so is a device without a proper ID.
 */
function psu_board_view(array $status): array
{
    $state = $status['state'] ?? null;
    $time = fn($value) => is_int($value) && $value >= 0 ? $value : null;
    $devices = [];
    foreach (array_slice(is_array($status['devices'] ?? null) ? $status['devices'] : [], 0, 50) as $device) {
        if (!is_array($device) || !is_string($device['id'] ?? null) || preg_match('/^[0-9a-f]{12}$/D', $device['id']) !== 1) {
            continue;
        }
        $devices[] = ['id' => $device['id'], 'name' => psu_board_name($device['name'] ?? null), 'added' => $time($device['added'] ?? null),
                      'seen' => $time($device['seen'] ?? null), 'helper' => ($device['helper'] ?? false) === true,
                      'notify' => ($device['notify'] ?? false) === true];
    }
    return [
        'on' => is_int($status['port'] ?? null),
        'state' => in_array($state, ['off', 'running', 'stopped', 'missing'], true) ? $state : 'unknown',
        'url' => psu_board_url($status['url'] ?? null),
        'trusted' => is_bool($status['trusted'] ?? null) ? $status['trusted'] : null,
        'version' => psu_board_text($status['version'] ?? null, 40),
        'note' => psu_board_text($status['note'] ?? null, 300),
        'devices' => $devices,
    ];
}

/**
 * An invitation for one device, as board-invite prints it: the address with the one-time code behind it, the address and the
 * code for whoever has to type them, the time it ends, and the QR code as an SVG path. One wrong field, and there is none.
 */
function psu_board_invitation(array $data): ?array
{
    $code = psu_str($data['code'] ?? null);
    $url = psu_board_url($data['url'] ?? null, str_replace('-', '', $code));
    $qr = is_array($data['qr'] ?? null) ? $data['qr'] : [];
    $size = $qr['size'] ?? null;
    $path = $qr['path'] ?? null;
    if (preg_match('/^[A-Z2-9]{4}-[A-Z2-9]{4}$/D', $code) !== 1 || $url === '' || !is_int($data['until'] ?? null)
        || !is_int($size) || $size < 21 || $size > 177
        || !is_string($path) || strlen($path) > 20000 || preg_match('/^[Mhvz0-9 -]+$/D', $path) !== 1) {
        return null;
    }
    $short = psu_str($data['short'] ?? null);
    return ['url' => $url, 'address' => preg_match('/^[0-9]{1,3}(?:\.[0-9]{1,3}){3}:[1-9][0-9]{3,4}$/D', $short) === 1 ? $short : strstr($url, '#', true),
            'code' => $code, 'until' => $data['until'], 'qr' => ['size' => $size, 'path' => $path]];
}

/** A non-negative number (int or float) or null; anything else is null. */
function psu_num_or_null($value, float $max = 1.0e15)
{
    return (is_int($value) || is_float($value)) && $value >= 0 && $value <= $max ? $value : null;
}

/**
 * What the Incus table and the dashboard tile may show of incus-overview: per instance (play seats and workload containers)
 * name, state, IPv4 addresses, CPU percent and memory, plus the two daemons' state and the workloads limits. Everything else
 * is dropped, and a name or state that is not well-formed drops its row.
 */
function psu_incus_view(array $data, string $serverAddress = ''): array
{
    // shortcut: prefer the server's IPv4 /24 for display, use interface metadata if multiple LANs need ranking.
    $prefix = filter_var($serverAddress, FILTER_VALIDATE_IP, FILTER_FLAG_IPV4) ? substr($serverAddress, 0, strrpos($serverAddress, '.') + 1) : '';
    $rows = function ($list, bool $withAutostart) use ($prefix): array {
        $out = [];
        foreach (array_slice(is_array($list) ? $list : [], 0, 64) as $inst) {
            if (!is_array($inst) || !is_string($inst['name'] ?? null) || !is_string($inst['status'] ?? null)
                || preg_match('/^[a-z0-9][a-z0-9-]{0,62}$/D', $inst['name']) !== 1
                || preg_match('/^[A-Za-z]{1,16}$/D', $inst['status']) !== 1) {
                continue;
            }
            $local = $other = [];
            foreach (array_slice(is_array($inst['ips'] ?? null) ? $inst['ips'] : [], 0, 32) as $ip) {
                if (!is_string($ip) || !filter_var($ip, FILTER_VALIDATE_IP, FILTER_FLAG_IPV4)) { continue; }
                if (str_starts_with($ip, $prefix)) { $local[] = $ip; } else { $other[] = $ip; }
            }
            $row = ['name' => $inst['name'], 'status' => $inst['status'], 'ips' => array_merge($local, $other),
                    'cpu_pct' => psu_num_or_null($inst['cpu_pct'] ?? null, 100000.0),
                    'mem_bytes' => psu_num_or_null($inst['mem_bytes'] ?? null), 'mem_max' => psu_num_or_null($inst['mem_max'] ?? null)];
            if ($withAutostart) {
                $row['autostart'] = ($inst['autostart'] ?? false) === true;
            }
            $out[] = $row;
        }
        return $out;
    };
    $play = is_array($data['play'] ?? null) ? $data['play'] : [];
    $wl = is_array($data['workloads'] ?? null) ? $data['workloads'] : [];
    $playStates = ['idle', 'busy', 'running', 'needs-recovery'];
    $wlStates = ['stopped', 'starting', 'running', 'degraded', 'stopping', 'failed', 'orphaned'];
    $cpus = is_string($wl['cpus'] ?? null) && preg_match('/^[0-9]+(?:[,-][0-9]+)*$/D', $wl['cpus']) === 1 ? $wl['cpus'] : '';
    return [
        'play' => [
            'state' => is_string($play['state'] ?? null) && in_array($play['state'], $playStates, true) ? $play['state'] : 'unknown',
            'seats' => $rows($play['seats'] ?? null, false),
        ],
        'workloads' => [
            'state' => is_string($wl['state'] ?? null) && in_array($wl['state'], $wlStates, true) ? $wl['state'] : 'stopped',
            'memory_max_mb' => is_int($wl['memory_max_mb'] ?? null) && $wl['memory_max_mb'] >= 0 && $wl['memory_max_mb'] <= 100000000 ? $wl['memory_max_mb'] : 0,
            'cpus' => $cpus,
            'instances' => $rows($wl['instances'] ?? null, true),
        ],
    ];
}

/** @return array{code:int,out:string,err:string,timeout:bool} */
function psu_run_ctl(array $args, int $timeoutSeconds = 60): array
{
    if (!psu_ctl_args_ok($args)) {
        return ['code' => 1, 'out' => '', 'err' => 'rejected by allowlist', 'timeout' => false];
    }
    $env = ['PATH' => '/usr/sbin:/usr/bin:/sbin:/bin', 'LANG' => 'C'];
    foreach (['POLYSEAT_ROOT', 'POLYSEAT_CRASH_AT', 'POLYSEAT_FAKE_FREE_KB'] as $testVar) {
        if (defined('PSU_TEST_ENV') && isset(PSU_TEST_ENV[$testVar])) {
            $env[$testVar] = PSU_TEST_ENV[$testVar];
        }
    }
    $process = @proc_open([psu_ctl_path(), ...$args], [0 => ['file', '/dev/null', 'r'], 1 => ['pipe', 'w'], 2 => ['pipe', 'w']], $pipes, '/', $env);
    if (!is_resource($process)) {
        return ['code' => 127, 'out' => '', 'err' => 'controller not runnable', 'timeout' => false];
    }
    stream_set_blocking($pipes[1], false);
    stream_set_blocking($pipes[2], false);
    $out = $err = '';
    $deadline = microtime(true) + $timeoutSeconds;
    $timedOut = false;
    while (true) {
        $out .= (string)stream_get_contents($pipes[1]);
        $err .= (string)stream_get_contents($pipes[2]);
        $status = proc_get_status($process);
        if (!$status['running']) {
            break;
        }
        if (microtime(true) > $deadline) {
            proc_terminate($process, 15);
            usleep(300000);
            $timedOut = true;
            break;
        }
        if (strlen($out) > 1048576) {
            proc_terminate($process, 15);
            break;
        }
        usleep(50000);
    }
    $out .= (string)stream_get_contents($pipes[1]);
    $err .= (string)stream_get_contents($pipes[2]);
    fclose($pipes[1]);
    fclose($pipes[2]);
    $code = proc_close($process);
    if (isset($status) && $status['running'] === false && isset($status['exitcode']) && $status['exitcode'] >= 0) {
        $code = $status['exitcode'];
    }
    return ['code' => $timedOut ? 124 : $code, 'out' => substr($out, 0, 1048576), 'err' => substr($err, 0, 65536), 'timeout' => $timedOut];
}

function psu_json_from(array $result): ?array
{
    if ($result['code'] !== 0) {
        return null;
    }
    $data = json_decode($result['out'], true);
    return is_array($data) ? $data : null;
}

/** Short, control-character-free operator hint taken from the controller's own error lines. */
function psu_detail(string $stderr): string
{
    $lines = array_values(array_filter(array_map('trim', explode("\n", $stderr))));
    $last = $lines === [] ? '' : (string)end($lines);
    $last = preg_replace('/[^\x20-\x7e]/', '?', $last) ?? '';
    return substr($last, 0, 300);
}

/* --------------------------------------------------------- confirmations ---- */

/** Expected POST value after confirmation. The UI supplies it on click for stops. */
function psu_confirm_phrase(string $action, string $subject = ''): string
{
    switch ($action) {
        case 'activate': return 'ACTIVATE ' . substr($subject, 0, 8);
        case 'rollback': return 'ROLLBACK';
        case 'recover': return 'RECOVER';
        case 'stop': return 'STOP';
        case 'play_stop': return 'STOP';
        case 'play_recover': return 'WIEDERHERSTELLEN';
        case 'workloads_stop': return 'STOP WORKLOADS'; // not STOP: the containers of the owner's dev box go down with it
        case 'workload_stop': return $subject; // one container: its exact name
        case 'restart': return 'RESTART';
        case 'config_reset': return 'RESET';
    }
    return '';
}

/* ------------------------------------------------------------------- GPU ---- */

const PSU_SEAT_GPU = '0000:01:00.0';

/**
 * Who has the seat GPU, read-only: the kernel driver bound to it (sysfs) and the hold files that play sessions and VMs leave
 * (tests define PSU_SYSFS_DIR and PSU_HOLD_DIR). owner: host (the vendor driver), vm (a passthrough stub driver, which all
 * start with "vf"), none (no driver) or other.
 *
 * @return array{pci:string,driver:?string,owner:string,holds:list<string>}
 */
function psu_gpu_view(): array
{
    $sys = defined('PSU_SYSFS_DIR') ? PSU_SYSFS_DIR : '/sys';
    $link = @readlink($sys . '/bus/pci/devices/' . PSU_SEAT_GPU . '/driver');
    $driver = is_string($link) ? basename($link) : null;
    if ($driver !== null && preg_match('/^[a-z0-9_-]{1,32}$/D', $driver) !== 1) {
        $driver = null;
    }
    $owner = $driver === null ? 'none' : ($driver === 'nvidia' ? 'host' : (str_starts_with($driver, 'vf') ? 'vm' : 'other'));
    $holds = [];
    $dir = defined('PSU_HOLD_DIR') ? PSU_HOLD_DIR : '/var/run/gpu-holds';
    foreach (is_dir($dir) ? (array)scandir($dir) : [] as $name) {
        if (is_string($name) && preg_match('/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/D', $name) === 1) {
            $holds[] = $name;
        }
        if (count($holds) >= 16) {
            break;
        }
    }
    sort($holds);
    return ['pci' => PSU_SEAT_GPU, 'driver' => $driver, 'owner' => $owner, 'holds' => $holds];
}

/* --------------------------------------------------------------- handler ---- */

/**
 * @return array{0:int,1:array<string,string>,2:string} status, headers, JSON body
 */
function psu_handle(array $server, array $get, array $post): array
{
    $headers = ['Content-Type' => 'application/json; charset=utf-8', 'Cache-Control' => 'no-store',
                'X-Content-Type-Options' => 'nosniff'];
    $reply = function (int $status, array $body) use ($headers): array {
        return [$status, $headers, (string)json_encode($body, JSON_UNESCAPED_SLASHES)];
    };
    $method = psu_str($server['REQUEST_METHOD'] ?? '');

    if ($method === 'GET') {
        $action = psu_str($get['action'] ?? '');
        $map = [
            'status' => ['status', '--json'], 'metrics' => ['metrics'], 'list' => ['list'], 'config' => ['config-get'],
        ];
        if (isset($map[$action])) {
            $data = psu_json_from(psu_run_ctl($map[$action], 30));
            return $data === null ? $reply(502, ['ok' => false, 'error' => 'unavailable']) : $reply(200, ['ok' => true, 'data' => $data]);
        }
        if ($action === 'logs') {
            $which = psu_str($get['which'] ?? 'controller');
            $lines = psu_str($get['lines'] ?? '100');
            $result = psu_run_ctl(['logs', $which, $lines], 15);
            return $result['code'] === 0 ? $reply(200, ['ok' => true, 'data' => $result['out']]) : $reply(400, ['ok' => false, 'error' => 'params']);
        }
        if ($action === 'play') {
            // Read-only. The controller exits 2 when no play session runs and says why on stdout (idle, busy, or an
            // abnormal end that needs recovery): an answer, not a failure. "data" is the running session, as before.
            $state = psu_play_state(psu_run_ctl(['polyseatd-status'], 15));
            if ($state === null) {
                return $reply(502, ['ok' => false, 'error' => 'unavailable']);
            }
            return $reply(200, ['ok' => true, 'data' => $state['status'] === null ? null : psu_play_view($state['status']),
                                'state' => $state['state'], 'reason' => $state['reason'], 'last_end' => $state['last_end'],
                                'now' => time()]);
        }
        if ($action === 'workloads') {
            // Read-only. The controller refuses (exit 2) in a build without the workloads daemon; the card then hides itself.
            $result = psu_run_ctl(['workloads-status'], 15);
            $data = psu_json_from($result);
            if ($data !== null) {
                return $reply(200, ['ok' => true, 'data' => psu_workloads_view($data), 'now' => time()]);
            }
            return $result['code'] === 2 ? $reply(200, ['ok' => true, 'data' => null, 'now' => time()])
                                         : $reply(502, ['ok' => false, 'error' => 'unavailable']);
        }
        if ($action === 'incus') {
            // Read-only: play seats and workload containers in one list. The controller refuses (exit 2) in a build without
            // the workloads daemon; the page then shows the play part it has from the other actions.
            $result = psu_run_ctl(['incus-overview'], 15);
            $data = psu_json_from($result);
            if ($data !== null) {
                return $reply(200, ['ok' => true, 'data' => psu_incus_view($data, psu_str($server['SERVER_ADDR'] ?? '')), 'now' => time()]);
            }
            return $result['code'] === 2 ? $reply(200, ['ok' => true, 'data' => null, 'now' => time()])
                                         : $reply(502, ['ok' => false, 'error' => 'unavailable']);
        }
        if ($action === 'gpu') {
            return $reply(200, ['ok' => true, 'data' => psu_gpu_view(), 'now' => time()]);
        }
        if ($action === 'board') {
            // Read-only. "data" is null, and the card hides itself, where there is no phone board: the controller refuses (exit 2) in
            // a signed build, and says "missing" without a reason in an owner build that brought none. If it was turned on before
            // such an update, the card stays: that is where it can be turned off.
            $result = psu_run_ctl(['board-status'], 18);
            $data = psu_json_from($result);
            if ($data !== null) {
                $view = psu_board_view($data);
                $none = $view['state'] === 'missing' && $view['note'] === '' && !$view['on'];
                return $reply(200, ['ok' => true, 'data' => $none ? null : $view, 'now' => time()]);
            }
            return $result['code'] === 2 ? $reply(200, ['ok' => true, 'data' => null, 'now' => time()])
                                         : $reply(502, ['ok' => false, 'error' => 'unavailable']);
        }
        if ($action === 'diag') {
            $result = psu_run_ctl(['diagnose'], 30);
            return $reply(200, ['ok' => true, 'data' => $result['out'] . $result['err']]);
        }
        return $reply(400, ['ok' => false, 'error' => 'params']);
    }

    if ($method !== 'POST') {
        return $reply(405, ['ok' => false, 'error' => 'method']);
    }
    if (!psu_origin_ok($server)) {
        return $reply(403, ['ok' => false, 'error' => 'origin']);
    }
    if (!psu_csrf_ok(is_string($post['psu_csrf'] ?? null) ? $post['psu_csrf'] : null, psu_csrf_expected())) {
        return $reply(403, ['ok' => false, 'error' => 'csrf']);
    }

    $action = psu_str($post['action'] ?? '');
    $args = null;
    $phrase = '';
    switch ($action) {
        case 'service':
            $do = psu_str($post['do'] ?? '');
            if (!in_array($do, ['start', 'stop', 'restart'], true)) {
                return $reply(400, ['ok' => false, 'error' => 'params']);
            }
            $args = [$do];
            $phrase = $do === 'start' ? '' : psu_confirm_phrase($do);
            break;
        case 'activate':
            $sha = psu_str($post['sha'] ?? '');
            if (preg_match('/^[0-9a-f]{64}$/D', $sha) !== 1) {
                return $reply(400, ['ok' => false, 'error' => 'params']);
            }
            $args = ['activate', $sha, '--approve'];
            $phrase = psu_confirm_phrase('activate', $sha);
            break;
        case 'play_start':
            $gpu = $post['gpu'] ?? 'nvidia';
            if (!in_array($gpu, ['nvidia', 'intel'], true)) {
                return $reply(400, ['ok' => false, 'error' => 'params']);
            }
            $args = $gpu === 'intel' ? ['play-start', '--intel'] : ['play-start'];
            break;
        case 'play_stop':
            $args = ['play-stop'];
            $phrase = psu_confirm_phrase('play_stop');
            break;
        case 'play_recover':
            $args = ['play-recover'];
            $phrase = psu_confirm_phrase('play_recover');
            break;
        case 'play_extend':
            // Never destructive: the controller only ever moves the end later, and at most to 24 h after the start.
            $args = ['play-extend', psu_str($post['minutes'] ?? '')];
            break;
        case 'board_on': case 'board_off': case 'board_invite':
            $args = [strtr($action, '_', '-')];
            break;
        case 'board_disconnect':
            $args = ['board-disconnect', psu_str($post['id'] ?? '')];
            break;
        case 'workloads_start':
            $args = ['workloads-start'];
            break;
        case 'workloads_stop':
            $args = ['workloads-stop'];
            $phrase = psu_confirm_phrase('workloads_stop');
            break;
        case 'workload_start': case 'workload_stop':
            // One workload container (never a seat). The stop confirmation must match its exact name.
            $name = psu_str($post['name'] ?? '');
            if (preg_match('/^[a-z0-9][a-z0-9-]{0,62}$/D', $name) !== 1) {
                return $reply(400, ['ok' => false, 'error' => 'params']);
            }
            $args = [$action === 'workload_start' ? 'workloads-instance-start' : 'workloads-instance-stop', $name];
            $phrase = $action === 'workload_stop' ? psu_confirm_phrase('workload_stop', $name) : '';
            break;
        case 'rollback':
            $args = ['rollback', '--approve'];
            $phrase = psu_confirm_phrase('rollback');
            break;
        case 'recover':
            $args = ['recover', '--approve'];
            $phrase = psu_confirm_phrase('recover');
            break;
        case 'config_reset':
            $args = ['config-reset'];
            $phrase = psu_confirm_phrase('config_reset');
            break;
        case 'config_apply':
            $pairs = [];
            foreach (array_keys(psu_schema()) as $key) {
                if (isset($post[$key])) {
                    if (!is_string($post[$key])) {
                        return $reply(400, ['ok' => false, 'error' => 'params']);
                    }
                    $pairs[] = $key . '=' . $post[$key];
                }
            }
            if ($pairs === []) {
                return $reply(400, ['ok' => false, 'error' => 'params']);
            }
            $args = ['config-set', ...$pairs];
            break;
        default:
            return $reply(400, ['ok' => false, 'error' => 'params']);
    }
    if (!psu_ctl_args_ok($args)) {
        return $reply(400, ['ok' => false, 'error' => 'params']);
    }
    if ($phrase !== '' && !hash_equals($phrase, psu_str($post['confirm'] ?? ''))) {
        return $reply(400, ['ok' => false, 'error' => 'confirm', 'expected_hint' => $phrase]);
    }

    // Early, friendlier refusal; the controller enforces the gate independently.
    $status = psu_json_from(psu_run_ctl(['status', '--json'], 20));
    if ($status === null || ($status['release_gate'] ?? 'closed') === 'closed') {
        return $reply(423, ['ok' => false, 'error' => 'locked',
                            'detail' => 'The release gate is closed: changes are disabled in this WIP build.']);
    }

    // The WebUI starts a session only where the build says an admin's click is the approval; elsewhere it is the console's.
    if ($action === 'play_start' && ($status['approval_mode'] ?? 'signed') !== 'owner') {
        return $reply(423, ['ok' => false, 'error' => 'locked',
                            'detail' => 'This build needs a signed approval: start the session on the console.']);
    }
    // Recovery writes Incus' clean-stop record and puts the host back: an admin's click is its approval in an owner build only.
    if ($action === 'play_recover' && ($status['approval_mode'] ?? 'signed') !== 'owner') {
        return $reply(423, ['ok' => false, 'error' => 'locked',
                            'detail' => 'This build needs the operator on the console to recover a session.']);
    }

    // The permanent workloads daemon exists only where an admin's click is the approval too.
    if (in_array($action, ['workloads_start', 'workloads_stop', 'workload_start', 'workload_stop'], true) && ($status['approval_mode'] ?? 'signed') !== 'owner') {
        return $reply(423, ['ok' => false, 'error' => 'locked',
                            'detail' => 'This build has no workloads daemon: it needs an owner-mode build.']);
    }

    // Both are the owner's own. A signed build has no phone board, and the end of its session is part of the signature.
    if (in_array($action, ['play_extend', 'board_on', 'board_off', 'board_invite', 'board_disconnect'], true) && ($status['approval_mode'] ?? 'signed') !== 'owner') {
        return $reply(423, ['ok' => false, 'error' => 'locked',
                            'detail' => $action === 'play_extend' ? 'This build cannot move the end of a session: its approval is signed.'
                                                                  : 'This build has no phone board: it needs an owner-mode build.']);
    }

    // play-start verifies and stages hundreds of MB from the flash drive before it returns; play-recover reads the process
    // table and every instance's backup.yaml first; workloads-start verifies the runtime; play-extend waits until every part of
    // the session has taken the new end over, and board-on until the board has opened its address.
    $slow = in_array($action, ['service', 'activate', 'rollback', 'recover', 'play_start', 'play_recover', 'workloads_start', 'workload_start', 'workload_stop',
                               'play_extend', 'board_on', 'board_off'], true);
    $result = psu_run_ctl($args, $slow ? 240 : 30);
    if ($result['timeout']) {
        return $reply(504, ['ok' => false, 'error' => 'timeout']);
    }
    if ($result['code'] !== 0) {
        return $reply(409, ['ok' => false, 'error' => 'failed', 'exit' => $result['code'], 'detail' => psu_detail($result['err'])]);
    }
    if ($action === 'play_extend') {
        // The new end is the controller's answer, not what was asked for: it may have been cut to 24 h after the start.
        $end = psu_json_from($result);
        return $reply(200, ['ok' => true, 'detail' => '', 'now' => time(), 'capped' => ($end['capped'] ?? false) === true,
                            'expires_at' => is_int($end['expires_at'] ?? null) ? $end['expires_at'] : null]);
    }
    if ($action === 'board_invite') {
        // Whoever reads this gets in. It is in this answer only, and nothing keeps that.
        $invitation = psu_board_invitation(psu_json_from($result) ?? []);
        return $invitation === null ? $reply(502, ['ok' => false, 'error' => 'unavailable'])
                                    : $reply(200, ['ok' => true, 'data' => $invitation, 'now' => time()]);
    }
    return $reply(200, ['ok' => true, 'detail' => psu_detail($result['err'])]);
}

/* ------------------------------------------------------------ view helpers ---- */

/** Wrapper classes: server-resolved theme plus the shared scope class. */
function psu_root_classes(array $display, string $extra = ''): string
{
    $theme = psu_theme($display);
    return trim('psu psu-theme-' . $theme['name'] . ($theme['light'] ? ' psu-light' : '') . ' ' . $extra);
}

/** Loads the shared script once, then initialises one view. Config is hex-escaped for inline use. */
function psu_boot_script(string $targetId, string $initFunction, array $config): string
{
    if (!in_array($initFunction, ['initTile', 'initTool', 'initSettings'], true)) {
        throw new InvalidArgumentException('unknown init function');
    }
    $src = psu_json_inline(psu_asset('js/psu.js'));
    $cfg = psu_json_inline($config);
    $id = psu_json_inline($targetId);
    return "<script>(function(){var cfg={$cfg},id={$id};function go(){var el=document.getElementById(id);"
        . "if(el&&window.PSU){window.PSU.{$initFunction}(el,cfg);}}"
        . "if(window.PSU){go();return;}var s=document.createElement('script');s.src={$src};s.onload=go;"
        . "document.head.appendChild(s);})();</script>";
}

const PSU_TAB_LABELS = ['general' => 'General', 'storage' => 'Storage & isolation', 'play' => 'Play', 'workloads' => 'Workloads',
                        'advanced' => 'Advanced'];

/** One settings row from a config-get entry. Everything dynamic is escaped. */
function psu_render_field(array $entry): string
{
    $key = (string)$entry['key'];
    $value = (string)($entry['value'] ?? '');
    $id = 'psu-f-' . strtolower($key);
    $label = psu_e($entry['label'] ?? $key);
    $attrs = ' class="psu-input" id="' . psu_e($id) . '" name="' . psu_e($key) . '" data-key="' . psu_e($key) . '"';
    if (($entry['type'] ?? '') === 'enum') {
        $control = '<select' . $attrs . '>';
        foreach ((array)($entry['values'] ?? []) as $option) {
            $control .= '<option value="' . psu_e($option) . '"' . ($option === $value ? ' selected' : '') . '>' . psu_e($option) . '</option>';
        }
        $control .= '</select>';
    } elseif (($entry['type'] ?? '') === 'int') {
        $control = '<input type="text" inputmode="numeric" autocomplete="off"' . $attrs . ' value="' . psu_e($value) . '"'
            . ' data-min="' . psu_e($entry['min'] ?? '') . '" data-max="' . psu_e($entry['max'] ?? '') . '">';
    } else {
        $control = '<input type="text" autocomplete="off" spellcheck="false"' . $attrs . ' value="' . psu_e($value) . '"'
            . ' placeholder="' . psu_e((string)($entry['default'] ?? '') !== '' ? $entry['default']
                : ($key === 'WORKLOADS_INSTANCES' ? 'e.g. ubuntudev'
                : (($entry['type'] ?? '') === 'string' ? 'e.g. 0-15 or seat1=0-7;seat2=8-15' : '/mnt/pool/polyseat'))) . '">';
    }
    $default = $entry['default'] === '' ? '(none)' : (string)$entry['default'];
    $help = $label . '<br><span class="psu-muted">Default: ' . psu_e($default)
        . (!empty($entry['locked_while_running']) ? ' &middot; locked while the service runs' : '') . '</span>';
    return '<div class="psu-field"><label for="' . psu_e($id) . '">' . psu_e((string)($entry['title'] ?? $key)) . '</label>'
        . '<div>' . $control . '<div class="psu-help">' . $help . '</div></div></div>';
}

/** @param array<int,array> $entries from config-get */
function psu_render_settings_tabs(array $entries): string
{
    $byTab = [];
    foreach ($entries as $entry) {
        $byTab[(string)($entry['tab'] ?? 'advanced')][] = $entry;
    }
    $tabs = $panels = '';
    $first = true;
    foreach (PSU_TAB_LABELS as $tab => $title) {
        if (empty($byTab[$tab])) {
            continue;
        }
        $tabs .= '<button type="button" role="tab" class="psu-tab" id="psu-tab-' . $tab . '" data-tab="' . $tab . '"'
            . ' aria-controls="psu-panel-' . $tab . '" aria-selected="' . ($first ? 'true' : 'false') . '">' . psu_e($title) . '</button>';
        $panels .= '<div role="tabpanel" class="psu-panel psu-card" id="psu-panel-' . $tab . '" aria-labelledby="psu-tab-' . $tab . '"'
            . ($first ? '' : ' hidden') . '>';
        foreach ($byTab[$tab] as $entry) {
            $panels .= psu_render_field($entry);
        }
        $panels .= '</div>';
        $first = false;
    }
    return '<div class="psu-tabs" role="tablist" aria-label="Settings">' . $tabs . '</div>' . $panels;
}
