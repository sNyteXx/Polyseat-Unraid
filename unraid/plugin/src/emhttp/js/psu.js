/* Polyseat for Unraid - WebUI logic (WIP). Vanilla JS; no external requests; data only enters the DOM as text nodes. */
(function (root) {
  'use strict';

  var PSU = {};
  var cfg = { api: '/plugins/polyseat-unraid/include/api.php', csrf: '', gate: 'closed' };

  /* ------------------------------------------------------------ pure helpers ---- */

  PSU.fmtKb = function (kb) {
    if (kb === null || kb === undefined || isNaN(kb)) { return '-'; }
    var units = ['KB', 'MB', 'GB', 'TB'];
    var v = Number(kb), i = 0;
    while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
    return (v >= 100 || i === 0 ? v.toFixed(0) : v.toFixed(1)) + ' ' + units[i];
  };

  PSU.pct = function (part, whole) {
    if (!whole || whole <= 0 || part === null || part === undefined) { return 0; }
    return Math.max(0, Math.min(100, (part / whole) * 100));
  };

  PSU.level = function (pct, warn, crit) {
    warn = warn === undefined ? 70 : warn;
    crit = crit === undefined ? 90 : crit;
    return pct >= crit ? 'crit' : (pct >= warn ? 'warn' : '');
  };

  PSU.stateView = function (status) {
    switch (status && status.state) {
      case 'RUNNING': return { text: 'Running', cls: 'ok' };
      case 'ACTIVE': return { text: 'Installed, stopped', cls: 'muted' };
      case 'ABSENT': return { text: 'Not installed', cls: 'muted' };
      case 'JOURNAL_PENDING': return { text: 'Recovery needed', cls: 'crit' };
      case 'CORRUPT': return { text: 'State corrupt', cls: 'crit' };
      default: return { text: 'Unavailable', cls: 'crit' };
    }
  };

  PSU.gateView = function (gate, mode) {
    if (gate === 'open') { return { text: 'Changes enabled', cls: 'ok' }; }
    if (gate === 'test-host') { return { text: 'Test build', cls: 'warn' }; }
    /* an owner build is a canary build whose approval is the admin's click: not "locked", and said so */
    if (gate === 'canary' && mode === 'owner') { return { text: 'Owner mode', cls: 'ok' }; }
    return { text: 'Locked (WIP)', cls: 'warn' };
  };

  /* What this build isolates, in an owner build (the page ships the older texts for every other build). */
  PSU.isolationText = function (status) {
    if (!status || status.release_gate !== 'canary' || status.approval_mode !== 'owner') { return null; }
    return {
      network: 'polyseatd is reachable on the LAN at :47800 while a session runs (nothing listens otherwise); the phone board, if you ' +
        'turned it on, listens on one port of this server\'s LAN address, encrypted and for connected devices only; seats and workload ' +
        'containers are bridged onto br0; no firewall or routing changes',
      gpu: 'Play uses the NVIDIA RTX. Intel iGPU debug renders and streams on Intel, keeping the RTX available to local AI. The GPU admission guard checks VM ownership.',
      data: 'Seats and Incus: /mnt/cache/polyseat; games: the library dataset (LIBRARY_PATH); workloads: /mnt/cache/polyseat/workloads. ' +
        'The plugin never removes any of it'
    };
  };

  /* Mirrors psu_confirm_phrase() in include/lib.php. */
  PSU.confirmPhrase = function (action, subject) {
    switch (action) {
      case 'activate': return 'ACTIVATE ' + String(subject || '').slice(0, 8);
      case 'rollback': return 'ROLLBACK';
      case 'recover': return 'RECOVER';
      case 'stop': return 'STOP';
      case 'play_stop': return 'STOP';
      case 'play_recover': return 'WIEDERHERSTELLEN';
      case 'workloads_stop': return 'STOP WORKLOADS';
      case 'workload_stop': return String(subject || ''); /* one container: its exact name */
      case 'restart': return 'RESTART';
      case 'config_reset': return 'RESET';
      default: return '';
    }
  };

  PSU.classifyLogLine = function (line) {
    if (/\[error\]|\berror\b/i.test(line)) { return 'l-error'; }
    if (/\[warn\]|\bwarning\b/i.test(line)) { return 'l-warn'; }
    return '';
  };

  PSU.validateSetting = function (rule, value) {
    if (!rule) { return false; }
    if (rule.type === 'enum') { return rule.values.indexOf(value) !== -1; }
    if (rule.type === 'int') {
      return /^[0-9]{1,10}$/.test(value) && Number(value) >= rule.min && Number(value) <= rule.max;
    }
    if (rule.type === 'path' || rule.type === 'string') { return value === '' || new RegExp(rule.pattern).test(value); }
    return false;
  };

  /* Only a LAN address polyseatd serves can be opened; anything else from the API is dropped. */
  PSU.playUrl = function (url) {
    return typeof url === 'string' && /^https:\/\/[0-9]{1,3}(\.[0-9]{1,3}){3}:[0-9]{1,5}$/.test(url) ? url : '';
  };

  PSU.fmtDuration = function (seconds) {
    if (seconds === null || seconds === undefined || isNaN(seconds)) { return '-'; }
    if (seconds <= 0) { return 'ended'; }
    var min = Math.floor(seconds / 60);
    if (min < 1) { return 'under 1 min'; }
    return min >= 60 ? Math.floor(min / 60) + ' h ' + (min % 60) + ' min' : min + ' min';
  };

  /* Why a play session ended the way it did, in the owner's words. The reasons are the controller's (watchdog and recovery). */
  var END_TEXT = {
    'memory-floor': 'Session wegen Speichermangel beendet',
    'memory-floor-hard': 'Session wegen Speichermangel beendet (sofort gestoppt, weniger als 2 GiB frei)',
    'memory-floor-timeout': 'Session wegen Speichermangel beendet (das saubere Beenden dauerte zu lange)',
    'expired': 'Sitzungszeit abgelaufen',
    'stop-requested': 'Session gestoppt',
    'gpu-ownership-changed': 'GPU wurde einer VM zugeteilt, Session hart beendet',
    'resource-policy-or-budget': 'Ressourcengrenze verletzt, Session hart beendet',
    'host-not-restored': 'Die Host-Änderungen der Session wurden nicht zurückgesetzt',
    'session-process-gone': 'Der Prozess der Session ist verschwunden',
    'no-clean-stop': 'Kein sauberer Stopp aufgezeichnet'
  };

  PSU.endText = function (reason) {
    if (typeof reason !== 'string' || !/^[a-z][a-z0-9-]{0,63}$/.test(reason)) { return ''; }
    return END_TEXT[reason] || 'Session abnormal beendet (' + reason + ')';
  };

  /* resp is the API reply of action=play: data is null while no play session runs, state is idle | busy | running |
     needs-recovery (an older controller sends no state). Mirrors psu_play_state() and psu_play_view() in lib.php. */
  PSU.playState = function (resp) {
    if (!resp || !resp.ok) { return 'unknown'; }
    if (resp.state === 'idle' || resp.state === 'busy' || resp.state === 'running' || resp.state === 'needs-recovery') { return resp.state; }
    return resp.data ? 'running' : 'idle';
  };

  PSU.playView = function (resp, compact) {
    var none = { text: compact ? 'Idle' : 'No play session', cls: 'muted', url: '', seats: '-', remaining: '-', note: '' };
    if (!resp || !resp.ok) { return { text: 'Play status unavailable', cls: 'warn', url: '', seats: '-', remaining: '-', note: '' }; }
    var state = PSU.playState(resp);
    if (state === 'needs-recovery') {
      return { text: 'Wiederherstellung nötig', cls: 'crit', url: '', seats: '-', remaining: '-', note: PSU.endText(resp.reason) || 'Session abnormal beendet' };
    }
    if (state === 'busy') { return { text: 'Controller busy', cls: 'warn', url: '', seats: '-', remaining: '-', note: '' }; }
    var d = resp.data;
    if (!d) {
      var le = resp.last_end;
      none.note = le && le.reason ? PSU.endText(le.reason) + (le.recovered ? ' (wiederhergestellt)' : '') : '';
      return none;
    }
    var seats = Array.isArray(d.seats) ? runningCount(d.seats) : '-';
    var now = typeof resp.now === 'number' ? resp.now : Math.floor(Date.now() / 1000);
    var left = typeof d.expires_at === 'number' ? PSU.fmtDuration(d.expires_at - now) : '-';
    if (!d.alive) { return { text: 'Polyseat is down', cls: 'crit', url: '', seats: seats, remaining: left, note: '' }; }
    var label = compact ? 'Running' : 'Play session running';
    return { text: d.gpu_mode === 'intel' ? 'Intel iGPU debug running' : label, cls: 'ok', url: PSU.playUrl(d.url), seats: seats, remaining: left, note: '' };
  };

  /* Which Polyseat-card buttons may be pressed. Mirrors what the controller and lib.php enforce (they are the guards):
     a session starts only where the build lets an admin's click approve it, never while one runs or Incus is up. */
  PSU.playPhase = function (resp, action, log) {
    var state = PSU.playState(resp), d = (resp && resp.data) || {};
    var recent = (log || '').split('play-start: ').filter(function (x) { return x; }).pop() || '';
    if (action === 'stop') { return [-1, 'Seats werden beendet und der Host wird wiederhergestellt']; }
    if (state === 'needs-recovery') {
      return [0, /outside the seat policy/.test(recent) ? 'Geräteprüfung fehlgeschlagen. Logs prüfen und Wiederherstellen wählen.' :
        'Play wurde unterbrochen. Logs prüfen und Wiederherstellen wählen.'];
    }
    if (state === 'running' && d.alive) {
      var seats = Array.isArray(d.seats) ? d.seats : [];
      var up = seats.filter(function (x) { return /^(running|ready)$/i.test(x.status); });
      if (up.length) { return [5, up.map(function (x) { return x.name; }).join(', ') + ' · läuft']; }
      return [4, 'Play bereit · ' + (seats.length ? seats.map(function (x) { return x.name + ' (' + x.status + ')'; }).join(', ') : 'Seat im Tab Seats starten')];
    }
    if (state === 'running' && d.alive === false) { return [0, 'Polyseat antwortet nicht · Logs prüfen']; }
    if (!action && state !== 'busy') { return null; }
    if (/session launched|service started and healthy|start polyseatd/.test(recent)) { return [3, 'Incus und Polyseat starten']; }
    if (/staged in RAM|stopping the containers/.test(recent)) { return [2, 'GPU für Play vorbereiten']; }
    return [1, 'Runtime, Seat-Image und Dienst prüfen'];
  };

  PSU.playButtons = function (status, playResp) {
    var off = { start: false, stop: false, recover: false };
    if (!status || status.release_gate === 'closed' || !playResp || !playResp.ok) { return off; }
    var state = PSU.playState(playResp), owner = status.approval_mode === 'owner';
    return {
      start: owner && state === 'idle' && (status.state === 'ACTIVE' || status.state === 'ABSENT'),
      stop: state === 'running',
      /* only an abnormal end that the controller says needs recovery, and only where an admin's click may approve it */
      recover: owner && state === 'needs-recovery'
    };
  };

  /* A Start or Stop that was just confirmed stays disabled, and says what it is doing, until the play state changes: a second
     click on a slow Start would be a second start. pending maps 'start' | 'stop' to the time of the click. */
  var PENDING_TEXT = { start: 'Starting\u2026', stop: 'Stopping\u2026' };
  var PENDING_LABEL = { start: 'Start', stop: 'Stop' };
  var PENDING_MAX_MS = { start: 180000, stop: 360000 }; /* a start that fails between two polls must not lock the button for good */

  PSU.settlePending = function (pending, playResp, now) {
    var out = {};
    var known = !!playResp && !!playResp.ok;
    var state = PSU.playState(playResp);
    Object.keys(pending || {}).forEach(function (k) {
      var since = pending[k];
      if (!PENDING_TEXT[k] || typeof since !== 'number' || now - since > PENDING_MAX_MS[k]) { return; }
      if (known && ((k === 'start' && state !== 'idle') || (k === 'stop' && state !== 'running'))) { return; }
      out[k] = since;
    });
    return out;
  };

  PSU.playButtonView = function (key, allowed, pending) {
    if (pending && typeof pending[key] === 'number') { return { disabled: true, text: PENDING_TEXT[key] }; }
    return { disabled: !allowed, text: PENDING_LABEL[key] };
  };

  /* resp is the API reply of action=workloads: data is null in a build without the workloads daemon. Mirrors
     psu_workloads_view() in lib.php. */
  PSU.workloadsView = function (resp) {
    var states = {
      stopped: ['Stopped', 'muted'], starting: ['Starting', 'warn'], running: ['Running', 'ok'], degraded: ['Degraded', 'warn'],
      stopping: ['Stopping', 'warn'], failed: ['Failed', 'crit'], orphaned: ['Daemon without supervisor', 'crit']
    };
    if (!resp || !resp.ok) { return { available: true, text: 'Workloads status unavailable', cls: 'warn', instances: [], violations: [], note: '' }; }
    var d = resp.data;
    if (!d) { return { available: false, text: 'Not in this build', cls: 'muted', instances: [], violations: [], note: '' }; }
    var st = states[d.state] || states.stopped;
    var text = st[0], cls = st[1];
    if (d.state === 'running' && d.policy_ok === false) { text = 'Running, outside the policy'; cls = 'crit'; }
    return { available: true, text: text, cls: cls, state: d.state, enabled: !!d.enabled, instances: Array.isArray(d.instances) ? d.instances : [],
             violations: Array.isArray(d.violations) ? d.violations : [], note: d.note || '', cleanStop: d.clean_stop };
  };

  /* Which Workloads-card buttons may be pressed; the controller and lib.php are the guards. The daemon starts where an admin's
     click is the approval; stop is open while anything of it may run, including a daemon whose supervisor is gone. */
  PSU.workloadsButtons = function (status, resp) {
    var off = { start: false, stop: false };
    if (!status || status.release_gate === 'closed' || status.approval_mode !== 'owner' || !resp || !resp.ok || !resp.data) { return off; }
    var state = resp.data.state;
    return { start: state === 'stopped' || state === 'failed',
             stop: state === 'starting' || state === 'running' || state === 'degraded' || state === 'orphaned' };
  };

  /* ---- the Incus table: play seats and workload containers, one row each. resp is the API reply of action=incus; mirrors
     psu_incus_view() in lib.php. */

  PSU.fmtBytes = function (n) {
    return typeof n === 'number' && isFinite(n) && n >= 0 ? PSU.fmtKb(n / 1024) : '-';
  };

  /* Incus' own status words: Running is up, Stopped is quiet, anything else (Starting, Stopping, Frozen, ...) is in motion. */
  PSU.incusStatusClass = function (status) {
    if (status === 'Running') { return 'ok'; }
    if (status === 'Stopped') { return 'muted'; }
    return status === 'Error' ? 'crit' : 'warn';
  };

  PSU.incusRows = function (resp) {
    var d = resp && resp.ok ? resp.data : null;
    if (!d) { return []; }
    var rows = [];
    var play = d.play || {}, wl = d.workloads || {};
    var wlLimit = typeof wl.memory_max_mb === 'number' && wl.memory_max_mb > 0 ? wl.memory_max_mb * 1048576 : null;
    function ram(inst, fallbackLimit) {
      var limit = typeof inst.mem_max === 'number' ? inst.mem_max : fallbackLimit;
      if (typeof inst.mem_bytes !== 'number') { return '-'; }
      return PSU.fmtBytes(inst.mem_bytes) + ' / ' + (typeof limit === 'number' ? PSU.fmtBytes(limit) : 'no limit');
    }
    function cpu(inst) { return typeof inst.cpu_pct === 'number' ? inst.cpu_pct.toFixed(1) + ' %' : '-'; }
    (Array.isArray(play.seats) ? play.seats : []).forEach(function (s) {
      rows.push({ kind: 'seat', name: s.name, type: 'Seat', daemon: 'Play', status: s.status, cls: PSU.incusStatusClass(s.status),
                  ips: Array.isArray(s.ips) ? s.ips : [], cpu: cpu(s), ram: ram(s, null), memBytes: s.mem_bytes, autostart: '-' });
    });
    (Array.isArray(wl.instances) ? wl.instances : []).forEach(function (c) {
      rows.push({ kind: 'workload', name: c.name, type: 'Container', daemon: 'Workloads', status: c.status, cls: PSU.incusStatusClass(c.status),
                  ips: Array.isArray(c.ips) ? c.ips : [], cpu: cpu(c), ram: ram(c, wlLimit), memBytes: c.mem_bytes,
                  autostart: c.autostart ? 'yes' : 'no' });
    });
    return rows;
  };

  /* Start and Stop of one workload container. The daemon must be running (the controller refuses anything else), a start
     needs a stopped container and a stop a running one; seats are never offered: polyseatd manages them. */
  PSU.incusButtons = function (status, resp, row) {
    var off = { start: false, stop: false };
    var d = resp && resp.ok ? resp.data : null;
    if (!row || row.kind !== 'workload' || !d || !d.workloads || d.workloads.state !== 'running') { return off; }
    if (!status || status.release_gate === 'closed' || status.approval_mode !== 'owner') { return off; }
    return { start: row.status === 'Stopped', stop: row.status === 'Running' };
  };

  /* A confirmed Start or Stop keeps its button off, and the row says so, until the container's status changes (a stop takes up
     to two minutes). pending maps a container name to {action, from: the status at the click, since}. */
  var ROW_PENDING_MAX_MS = 200000;
  PSU.settleRowPending = function (pending, rows, now) {
    var out = {};
    Object.keys(pending || {}).forEach(function (name) {
      var p = pending[name];
      if (!p || typeof p.since !== 'number' || now - p.since > ROW_PENDING_MAX_MS) { return; }
      var row = (rows || []).filter(function (r) { return r.kind === 'workload' && r.name === name; })[0];
      if (row && row.status !== p.from) { return; }
      out[name] = p;
    });
    return out;
  };

  function runningCount(rows) {
    if (!rows.length) { return 'none yet'; }
    var up = rows.filter(function (r) { return r.status === 'Running'; }).length;
    return up + ' of ' + rows.length + ' running';
  }

  PSU.tileSummary = function (resp) {
    if (!resp || !resp.ok) { return 'Status unavailable'; }
    if (!resp.data) { return 'Not in this build'; }
    return runningCount(PSU.incusRows(resp));
  };

  /* metrics.persistent: where the plugin keeps data that outlives a session, with the room left there. Only well-formed rows. */
  PSU.persistentRows = function (rows) {
    if (!Array.isArray(rows)) { return []; }
    return rows.filter(function (r) {
      return r && typeof r.name === 'string' && typeof r.path === 'string' && typeof r.fstype === 'string' &&
        typeof r.total_kb === 'number' && typeof r.free_kb === 'number';
    }).slice(0, 8).map(function (r) {
      return { name: r.name, path: r.path, fstype: r.fstype, total: PSU.fmtKb(r.total_kb), free: PSU.fmtKb(r.free_kb) };
    });
  };

  PSU.errorText = function (resp) {
    var map = {
      origin: 'The request was rejected (origin check). Reload the page and try again.',
      csrf: 'Your session token is no longer valid. Reload the page and try again.',
      confirm: 'The confirmation text did not match.',
      params: 'The request was not valid.',
      locked: 'Changes are disabled in this WIP build (release gate closed).',
      failed: 'The controller refused or failed the action.',
      timeout: 'The action took too long and was stopped.',
      unavailable: 'The controller is not available.',
      internal: 'Internal error; see the system log.'
    };
    var base = map[resp && resp.error] || 'The action failed.';
    return resp && resp.detail ? base + ' ' + resp.detail : base;
  };

  /* ---- the GPU card. resp is the API reply of action=gpu; mirrors psu_gpu_view() in lib.php. The holds are the files in
     /var/run/gpu-holds: "polyseat-play" while a play session runs, "vm-<name>" while a VM that owns the GPU runs. */
  PSU.gpuView = function (resp) {
    var d = resp && resp.ok ? resp.data : null;
    if (!d) { return { text: 'Unavailable', cls: 'warn', pci: '-', driver: '-', holds: [] }; }
    var holds = Array.isArray(d.holds) ? d.holds.filter(function (x) { return typeof x === 'string'; }) : [];
    var vm = holds.filter(function (x) { return /^vm-/.test(x); })[0];
    var text, cls;
    if (vm) { text = 'VM ' + vm.slice(3); cls = 'warn'; }
    else if (holds.indexOf('polyseat-play') !== -1) { text = 'Play session'; cls = 'ok'; }
    else if (d.owner === 'vm') { text = 'Passed through to a VM'; cls = 'warn'; }
    else if (d.owner === 'host') { text = 'Host, free'; cls = 'muted'; }
    else if (d.owner === 'none') { text = 'No driver bound'; cls = 'muted'; }
    else { text = 'Other driver'; cls = 'warn'; }
    return { text: text, cls: cls, pci: d.pci || '-', driver: d.driver || 'none', holds: holds };
  };

  /* ---- moving the end of a play session. The controller is the guard: it only ever moves the end later, and at most to 24 h
     after the start. Offered where an admin's click may approve a session, and only while one runs. */
  PSU.extendAllowed = function (status, playResp) {
    return !!status && status.release_gate !== 'closed' && status.approval_mode === 'owner' &&
      PSU.playState(playResp) === 'running' && !!playResp.data && typeof playResp.data.expires_at === 'number';
  };

  /* resp is the reply of action=play_extend: the end as the controller confirmed it, which may be earlier than what was asked for. */
  PSU.extendDone = function (resp) {
    if (typeof resp.expires_at !== 'number' || typeof resp.now !== 'number') { return { kind: 'ok', text: 'The session ends later now.' }; }
    var left = PSU.fmtDuration(resp.expires_at - resp.now);
    return resp.capped ? { kind: 'warn', text: 'The session ends in ' + left + '. That is 24 h after its start; it cannot run longer.' }
                       : { kind: 'ok', text: 'The session now ends in ' + left + '.' };
  };

  /* ---- the Phone board card (docs/board.md). resp is the API reply of action=board: data is null where there is no phone board,
     and the card hides itself. Mirrors psu_board_view() in lib.php. */

  /* Only https on a plain host with a port becomes a link, with nothing behind it but the code of an invitation, if one is given;
     anything else from the API is dropped. Mirrors psu_board_url(). */
  PSU.boardUrl = function (url, code) {
    var match = typeof url === 'string' ? /^https:\/\/[A-Za-z0-9.-]{1,253}:([1-9][0-9]{3,4})\/(.*)$/.exec(url) : null;
    var good = !!match && Number(match[1]) >= 1024 && Number(match[1]) <= 65535 && match[2] === (code ? '#' + code : '');
    return good ? url : '';
  };

  function capital(text) { return text.charAt(0).toUpperCase() + text.slice(1); }

  /* When a device was there last. The board writes that down every ten minutes at most, so anything shorter is "just now". */
  PSU.fmtSeen = function (seen, now) {
    var min = typeof seen === 'number' && typeof now === 'number' ? (now - seen) / 60 : NaN;
    if (isNaN(min)) { return 'unknown'; }
    if (min < 11) { return 'just now'; }
    if (min < 60) { return Math.floor(min) + ' min ago'; }
    if (min < 48 * 60) { return Math.floor(min / 60) + ' h ago'; }
    return Math.floor(min / 1440) + ' days ago';
  };

  PSU.boardView = function (resp) {
    var d = resp && resp.ok ? resp.data : null;
    var view = { available: !!d, on: !!d && !!d.on, text: 'Status unavailable', cls: 'warn', url: '', version: '-', hint: '', note: '', devices: [] };
    if (!d) { return view; }
    function say(text, cls) { view.text = text; view.cls = cls; }
    view.version = d.version || '-';
    view.note = d.note ? capital(d.note) + '.' : '';
    view.devices = (Array.isArray(d.devices) ? d.devices : []).filter(function (x) { return x && /^[0-9a-f]{12}$/.test(x.id); }).map(function (x) {
      return { id: x.id, name: x.name || 'Device without a name', seen: PSU.fmtSeen(x.seen, resp.now),
               marks: [x.notify ? 'notifications' : '', x.helper ? 'Windows helper' : ''].filter(Boolean) };
    });
    if (d.state === 'missing') {
      say(d.note ? 'Damaged' : 'Not in this build', 'crit');
      view.note = view.note || 'This version of the plugin brings no phone board. Turn it off, or install a version that has one.';
    } else if (d.state === 'off') {
      say('Off', 'muted');
      view.hint = 'Shows on your phone what runs here, and starts, extends and stops a session. It is reached in your own network only.';
    } else if (!d.on && (d.state === 'running' || d.state === 'stopped')) {
      say('Still running', 'warn'); /* turned off, but its process is there */
    } else if (d.state === 'stopped') {
      say('Not running', 'crit');
    } else if (d.state === 'running') {
      view.url = PSU.boardUrl(d.url);
      if (view.url) {
        say('On', 'ok');
        view.hint = view.devices.length ? '' : 'No device is connected yet, so nobody can use it.';
      } else { say('No address', 'warn'); }
    }
    return view;
  };

  /* What the dialog "Connect a device" shows, from the reply of action=board_invite, or null. left is how long the code is valid
     from now on, in seconds and by the server's clock: the one in this browser may be wrong. */
  PSU.boardInvitation = function (resp) {
    var d = resp && resp.ok && resp.data ? resp.data : {}, qr = d.qr || {};
    var code = typeof d.code === 'string' && /^[A-Z2-9]{4}-[A-Z2-9]{4}$/.test(d.code) ? d.code : '';
    var url = code && PSU.boardUrl(d.url, code.replace('-', ''));
    if (!url || !(qr.size >= 21 && qr.size <= 177) || typeof qr.path !== 'string' || !/^[Mhvz0-9 -]+$/.test(qr.path) || !(d.until > 0 && resp.now > 0)) { return null; }
    return { url: url, address: typeof d.address === 'string' ? d.address : '', code: code, size: qr.size, path: qr.path, left: d.until - resp.now };
  };

  /* A confirmed Turn on or Turn off keeps the buttons off until a status arrives that was asked for after the controller had
     finished: a poll in between shows a board that is half on. pending is {key, since, done}, asked the time of the question. */
  var BOARD_PENDING_TEXT = { on: 'Turning on\u2026', off: 'Turning off\u2026' };
  var BOARD_PENDING_MAX_MS = 300000; /* longer than the longest answer: a lost one must not lock the buttons for good */
  PSU.settleBoard = function (pending, asked) {
    return !pending || (pending.done && asked >= pending.done) || asked - pending.since > BOARD_PENDING_MAX_MS ? null : pending;
  };

  /* The card's buttons; the controller and lib.php are the guards. Turning the board on is also what repairs it, so that stays on
     offer as long as anything about a board that is on is not right. The certificate is Unraid's, so it does not count. A device is
     connected after that: a repair may start the board again, and its codes are gone then. */
  PSU.boardButtons = function (status, resp, pending) {
    var d = resp && resp.ok ? resp.data : null, view = PSU.boardView(resp);
    var may = !!d && !pending && !!status && status.release_gate !== 'closed' && status.approval_mode === 'owner';
    var fine = view.cls === 'ok' && (!d.note || (d.trusted === false && !!d.version));
    function button(key, useful, label) {
      var mine = !!pending && pending.key === key;
      return { hidden: pending ? !mine : !!d && !useful, disabled: !may || !useful, text: mine ? BOARD_PENDING_TEXT[key] : label };
    }
    return { on: button('on', !!d && d.state !== 'missing' && !fine, d && d.on ? 'Turn on again' : 'Turn on'),
             off: button('off', !!d && (!!d.on || d.state === 'running' || d.state === 'stopped'), 'Turn off'),
             connect: { hidden: !fine || !!pending, disabled: !may || !fine, text: 'Connect a device' } };
  };

  /* The controller's last word, without the time stamp and the level of its log line; '' if there is none. */
  function lastWord(resp) {
    var line = /^(?:[0-9TZ:.-]+ )?\[[a-z]+\] (.+)$/.exec((resp && resp.detail) || '');
    return line ? capital(line[1]) : '';
  }

  /* After Turn on or Turn off. The last word on a board that is on has its address. */
  PSU.boardDone = function (resp) { return { kind: 'ok', text: lastWord(resp) || 'Done.' }; };

  /* --------------------------------------------------------------- DOM utils ---- */

  function h(tag, attrs, children) {
    var el = document.createElement(tag);
    Object.keys(attrs || {}).forEach(function (k) {
      if (k === 'text') { el.textContent = attrs[k]; } else if (k === 'class') { el.className = attrs[k]; } else { el.setAttribute(k, attrs[k]); }
    });
    (children || []).forEach(function (c) { if (c) { el.appendChild(typeof c === 'string' ? document.createTextNode(c) : c); } });
    return el;
  }

  function setText(scope, bind, text) {
    var nodes = scope.querySelectorAll('[data-bind="' + bind + '"]');
    for (var i = 0; i < nodes.length; i++) { nodes[i].textContent = text; }
  }

  function setPill(el, view) {
    if (!el) { return; }
    el.className = 'psu-pill ' + view.cls;
    el.textContent = view.text;
  }

  function setMeter(scope, bind, pct, label) {
    var bar = scope.querySelector('[data-meter="' + bind + '"]');
    if (bar) { bar.style.width = pct.toFixed(0) + '%'; bar.className = PSU.level(pct); }
    setText(scope, bind, label);
  }

  /* ----------------------------------------------------------------- network ---- */

  PSU.api = function (action, params) {
    var q = new URLSearchParams(Object.assign({ action: action }, params || {}));
    var ctl = new AbortController();
    var timer = setTimeout(function () { ctl.abort(); }, 20000);
    return fetch(cfg.api + '?' + q.toString(), { credentials: 'same-origin', cache: 'no-store', signal: ctl.signal,
      headers: { 'X-Requested-With': 'XMLHttpRequest' } })
      .then(function (r) { clearTimeout(timer); return r.json().catch(function () { return { ok: false, error: 'internal' }; }); })
      .catch(function () { clearTimeout(timer); return { ok: false, error: 'unavailable' }; });
  };

  PSU.post = function (action, fields) {
    var body = new URLSearchParams(Object.assign({ action: action, psu_csrf: cfg.csrf }, fields || {}));
    return fetch(cfg.api, { method: 'POST', credentials: 'same-origin', cache: 'no-store', body: body,
      headers: { 'X-CSRF-Token': cfg.csrf, 'X-Requested-With': 'XMLHttpRequest' } })
      .then(function (r) { return r.json().catch(function () { return { ok: false, error: 'internal' }; }); })
      .catch(function () { return { ok: false, error: 'unavailable' }; });
  };

  /* ------------------------------------------------------- confirmation modal ---- */

  // A poll can replace the focused row button even while the dialog is open.
  function restoreRowFocus(previous) {
    if (previous && previous.id && !previous.isConnected) {
      var replacement = document.getElementById(previous.id);
      if (replacement) { replacement.focus({ preventScroll: true }); }
    }
  }

  PSU.confirm = function (opts) {
    return new Promise(function (resolve) {
      var trigger = document.activeElement;
      var input = opts.phrase ? h('input', { type: 'text', class: 'psu-input', autocomplete: 'off', spellcheck: 'false',
                                             'aria-label': 'Confirmation text', 'aria-describedby': 'psu-prompt' }) : null;
      var ok = h('button', { type: 'button', class: 'psu-btn ' + (opts.danger ? 'danger' : 'primary'), text: opts.button || 'Confirm' });
      var cancel = h('button', { type: 'button', class: 'psu-btn', text: 'Cancel' });
      var box = h('dialog', { class: 'psu psu-modal', 'aria-labelledby': 'psu-title', 'aria-describedby': 'psu-description' }, [
        h('h3', { id: 'psu-title', text: opts.title }),
        h('div', { id: 'psu-description', text: opts.body }),
        input ? h('div', { id: 'psu-prompt', text: 'Type ' + opts.phrase + ' to confirm.' }) : null,
        input,
        h('div', { class: 'psu-actions' }, [cancel, ok])
      ]);
      if (input) {
        ok.disabled = true;
        input.addEventListener('input', function () { ok.disabled = input.value !== opts.phrase; });
      }
      cancel.addEventListener('click', function () { box.close(); });
      ok.addEventListener('click', function () { box.close('confirm'); });
      box.addEventListener('close', function () {
        box.remove();
        restoreRowFocus(trigger);
        resolve(box.returnValue === 'confirm' ? (input ? input.value : '') : null);
      });
      document.getElementById('psu-tool').appendChild(box);
      box.showModal();
    });
  };

  /* ------------------------------------------------------------------- tile ---- */

  function paintStatus(scope, status) {
    var sv = PSU.stateView(status), gv = PSU.gateView(status && status.release_gate, status && status.approval_mode);
    setPill(scope.querySelector('[data-bind="state-pill"]'), sv);
    setPill(scope.querySelector('[data-bind="gate-pill"]'), gv);
    setText(scope, 'version', (status && status.version) || '-');
    setText(scope, 'state-text', sv.text);
    var iso = PSU.isolationText(status);
    if (iso) { setText(scope, 'iso-network', iso.network); setText(scope, 'iso-gpu', iso.gpu); setText(scope, 'iso-data', iso.data); }
    var tileNote = scope.querySelector('[data-bind="tile-note"]');
    if (tileNote && iso) { tileNote.textContent = 'Owner mode: sessions are started and stopped on the control page'; }
  }

  function paintPlay(scope, resp) {
    var v = PSU.playView(resp, scope.id === 'psu-tool');
    var pills = scope.querySelectorAll('[data-bind="play-pill"]');
    for (var i = 0; i < pills.length; i++) { setPill(pills[i], v); }
    var urls = scope.querySelectorAll('[data-bind="play-url"]');
    for (var u = 0; u < urls.length; u++) {
      urls[u].textContent = v.url || '-';
      if (v.url) { urls[u].setAttribute('href', v.url); } else { urls[u].removeAttribute('href'); }
    }
    var details = scope.querySelector('[data-bind="play-details"]');
    if (details) { details.hidden = !(resp && resp.ok && resp.data); }
    setText(scope, 'play-seats', v.seats);
    setText(scope, 'play-remaining', v.remaining);
    setText(scope, 'play-note', v.note);
    setText(scope, 'play-text', v.text);
    var opens = scope.querySelectorAll('[data-bind="play-open"]');
    for (var j = 0; j < opens.length; j++) { opens[j].hidden = !v.url; }
  }

  function paintGpu(scope, resp) {
    var v = PSU.gpuView(resp);
    var pills = scope.querySelectorAll('[data-bind="gpu-pill"]');
    for (var i = 0; i < pills.length; i++) { setPill(pills[i], v); }
    setText(scope, 'gpu-pci', v.pci);
    setText(scope, 'gpu-driver', v.driver);
    var holds = scope.querySelectorAll('[data-bind="gpu-holds"]');
    for (var k = 0; k < holds.length; k++) {
      holds[k].textContent = '';
      if (!v.holds.length) { holds[k].textContent = 'none'; }
      v.holds.forEach(function (name) { holds[k].appendChild(h('span', { class: 'psu-chip', text: name })); });
    }
  }

  function paintWorkloads(scope, resp) {
    var v = PSU.workloadsView(resp);
    var card = scope.querySelector('[data-bind="workloads-card"]');
    if (card) { card.hidden = !v.available; }
    var pills = scope.querySelectorAll('[data-bind="workloads-pill"]');
    for (var i = 0; i < pills.length; i++) { setPill(pills[i], v); }
    setText(scope, 'workloads-note', v.note || (v.violations.length ? v.violations.join('; ') : ''));
    setText(scope, 'workloads-count', v.state ? runningCount(v.instances) : '-');
  }

  /* The Incus table of the page. pending (container name -> {action, from, since}) keeps a just-confirmed button off. */
  function paintIncus(scope, resp, status, pending, onAct) {
    var wl = resp && resp.ok && resp.data ? resp.data.workloads : null;
    setText(scope, 'workloads-memory', wl ? (wl.memory_max_mb > 0 ? PSU.fmtKb(wl.memory_max_mb * 1024) : 'unlimited') : '-');
    setText(scope, 'workloads-cpus', wl ? (wl.cpus || 'all') : '-');
    var all = PSU.incusRows(resp);
    setText(scope, 'instance-count', all.length ? runningCount(all) : '');
    /* the Overview lists seats and containers, the Containers tab only the containers */
    [['incus-rows', all], ['container-rows', all.filter(function (r) { return r.kind === 'workload'; })]].forEach(function (pair) {
      var body = scope.querySelector('[data-bind="' + pair[0] + '"]');
      if (body) { paintIncusRows(body, resp, status, pending, onAct, pair[1]); }
    });
  }

  function paintIncusRows(body, resp, status, pending, onAct, rows) {
    var focused = document.activeElement;
    var expanded = Array.from(body.querySelectorAll('details[open]'), function (d) { return d.dataset.instance; });
    body.textContent = '';
    if (!rows.length) {
      var text = !resp || !resp.ok ? 'Instance list unavailable.' : (!resp.data ? 'Not in this build.' : (body.getAttribute('data-bind') === 'container-rows' ? 'No workload containers yet.' : 'No seats or containers yet.'));
      body.appendChild(h('tr', {}, [h('td', { colspan: '9', class: 'psu-muted', text: text })]));
    }
    rows.forEach(function (r) {
      var id = 'psu-' + body.dataset.bind + '-' + r.kind + '-' + r.name;
      var allowed = PSU.incusButtons(status, resp, r);
      var busy = pending && pending[r.name];
      var actions = [];
      if (r.kind === 'workload') {
        var action = r.status === 'Running' ? 'stop' : (r.status === 'Stopped' ? 'start' : '');
        if (action) {
          var label = busy ? PENDING_TEXT[action] : PENDING_LABEL[action];
          var button = h('button', { type: 'button', id: id + '-' + action, class: 'psu-btn ' + (action === 'stop' ? 'danger' : 'primary'),
                                     'data-do': 'container-' + action, 'data-name': r.name, text: label, 'aria-label': label + ' ' + r.name });
          button.disabled = !allowed[action] || !!busy;
          button.addEventListener('click', function () { onAct(action, r); });
          actions.push(button);
        }
      }
      var address = r.ips[0] || '-';
      if (r.ips.length > 1) {
        address = h('details', { class: 'psu-ips', 'data-instance': id }, [
          h('summary', { id: id + '-ips' }, [address, h('span', { class: 'psu-muted', text: ' +' + (r.ips.length - 1) })]),
          h('div', { text: r.ips.slice(1).join('\n') })
        ]);
        address.open = expanded.includes(id);
      }
      body.appendChild(h('tr', {}, [
        h('td', { 'data-label': 'Name', class: 'psu-col-name' }, [h('strong', { text: r.name })]),
        h('td', { 'data-label': 'Type', text: r.type }),
        h('td', { 'data-label': 'Daemon', text: r.daemon }),
        h('td', { 'data-label': 'Status' }, [h('span', { class: 'psu-pill ' + r.cls, text: r.status })]),
        h('td', { 'data-label': 'IPv4' }, [address]),
        h('td', { 'data-label': 'CPU', text: r.cpu }),
        h('td', { 'data-label': 'RAM', text: r.ram }),
        h('td', { 'data-label': 'Autostart', text: r.autostart }),
        h('td', { class: 'psu-col-actions' }, [h('div', { class: 'psu-actions' }, actions)])
      ]));
    });
    restoreRowFocus(focused);
  }

  /* The dashboard tile: a status dot, the name, the address and the memory in use, per instance. Read-only. */
  function paintIncusTile(scope, resp) {
    setText(scope, 'tile-summary', PSU.tileSummary(resp));
    var list = scope.querySelector('[data-bind="incus-list"]');
    if (!list) { return; }
    list.textContent = '';
    var rows = PSU.incusRows(resp);
    if (!rows.length) {
      list.appendChild(h('div', { class: 'psu-muted', text: !resp || !resp.ok ? 'Instance list unavailable.' : 'No seats or containers.' }));
    }
    rows.forEach(function (r) {
      list.appendChild(h('div', { class: 'psu-tile-row', title: r.type + ' (' + r.daemon + '), ' + r.status }, [
        h('span', { class: 'psu-dot ' + r.cls, 'aria-label': r.status }),
        h('span', { class: 'psu-tile-name', text: r.name }),
        h('span', { class: 'psu-tile-ip', text: r.ips.length ? r.ips[0] : '-' }),
        h('span', { class: 'psu-tile-ram', text: PSU.fmtBytes(r.memBytes) })
      ]));
    });
  }

  function paintMetrics(scope, m) {
    if (!m) { return; }
    var memUsed = m.memory.total_kb - m.memory.available_kb;
    var memPct = PSU.pct(memUsed, m.memory.total_kb);
    var loadPct = PSU.pct(m.load[0], m.cpus);
    setMeter(scope, 'cpu', loadPct, 'load ' + m.load[0].toFixed(2) + ' / ' + m.cpus + ' cores');
    setMeter(scope, 'mem', memPct, PSU.fmtKb(memUsed) + ' / ' + PSU.fmtKb(m.memory.total_kb));
    setText(scope, 'daemon', m.daemon.running ? 'pid ' + m.daemon.pid : 'stopped');
    setText(scope, 'instances', m.incus && m.incus.reachable ? m.incus.running + ' / ' + m.incus.total : '-');
    setText(scope, 'daemon-mem', m.daemon.running ? PSU.fmtKb(m.daemon.rss_kb) : '-');
    if (m.data_dir) {
      var used = m.data_dir.total_kb - m.data_dir.free_kb;
      setMeter(scope, 'disk', PSU.pct(used, m.data_dir.total_kb), PSU.fmtKb(m.data_dir.free_kb) + ' free (' + m.data_dir.fstype + ')');
    } else {
      setMeter(scope, 'disk', 0, 'not configured');
    }
    /* The directories that really hold the data of an owner build (the DATA_DIR setting above is the old, bounded canary's). */
    var persistent = PSU.persistentRows(m.persistent);
    var meter = scope.querySelector('[data-bind="disk-meter"]');
    if (meter) { meter.hidden = !m.data_dir && persistent.length > 0; }
    var list = scope.querySelector('[data-bind="persistent"]');
    if (list) {
      list.textContent = '';
      persistent.forEach(function (row) {
        list.appendChild(h('dt', { text: row.name }));
        list.appendChild(h('dd', { text: row.path + ': ' + row.free + ' free of ' + row.total + ' (' + row.fstype + ')' }));
      });
      list.hidden = !persistent.length;
    }
  }

  function paintBoard(scope, resp, buttons, removing, onRemove) {
    var card = scope.querySelector('[data-bind="board-card"]');
    if (!card) { return; }
    var v = PSU.boardView(resp);
    if (resp && resp.ok) { card.hidden = !v.available; } /* no answer says nothing about whether this build has one */
    setPill(card.querySelector('[data-bind="board-pill"]'), v);
    card.querySelector('[data-bind="board-details"]').hidden = !v.on || (!v.url && v.version === '-');
    var link = card.querySelector('[data-bind="board-url"]');
    link.textContent = v.url || '-';
    if (v.url) { link.setAttribute('href', v.url); } else { link.removeAttribute('href'); }
    setText(card, 'board-version', v.version);
    setText(card, 'board-hint', v.hint);
    setText(card, 'board-note', v.note);
    paintDevices(card, v.devices, removing, onRemove);
    Object.keys(buttons).forEach(function (k) {
      var b = card.querySelector('[data-do="board-' + k + '"]');
      b.hidden = buttons[k].hidden;
      b.disabled = buttons[k].disabled;
      b.textContent = buttons[k].text;
    });
  }

  /* The connected devices. A name was typed on the device itself: it is somebody else's text, in any language. */
  function paintDevices(card, devices, removing, onRemove) {
    var list = card.querySelector('[data-bind="board-device-rows"]'), focused = document.activeElement;
    card.querySelector('[data-bind="board-devices"]').hidden = !devices.length;
    setText(card, 'board-device-count', String(devices.length)); /* the list scrolls, so it does not show by itself how long it is */
    list.textContent = '';
    devices.forEach(function (d) {
      var remove = h('button', { type: 'button', id: 'psu-device-' + d.id, class: 'psu-btn danger', text: 'Remove', 'aria-label': 'Remove ' + d.name });
      remove.disabled = !!removing[d.id];
      remove.addEventListener('click', function () { onRemove(d); });
      var marks = d.marks.map(function (mark) { return h('span', { class: 'psu-chip', text: mark }); });
      list.appendChild(h('li', { class: 'psu-device' }, [
        h('div', {}, [h('bdi', { text: d.name }), h('div', { class: 'psu-chips psu-muted' }, [h('span', { text: 'Last seen: ' + d.seen })].concat(marks))]),
        remove
      ]));
    });
    restoreRowFocus(focused);
  }

  function poll(scope, intervalMs) {
    var timer = null;
    function tick() {
      if (document.hidden) { return; }
      Promise.all([PSU.api('status'), PSU.api('metrics'), PSU.api('play'), PSU.api('workloads'), PSU.api('incus')]).then(function (r) {
        if (r[0].ok) { paintStatus(scope, r[0].data); cfg.gate = r[0].data.release_gate; scope.dispatchEvent(new CustomEvent('psu:status', { detail: r[0].data })); }
        else { paintStatus(scope, null); }
        if (r[1].ok) { paintMetrics(scope, r[1].data); }
        paintPlay(scope, r[2]);
        paintWorkloads(scope, r[3]);
        paintIncusTile(scope, r[4]);
      });
    }
    document.addEventListener('visibilitychange', function () { if (!document.hidden) { tick(); } });
    tick();
    timer = setInterval(tick, intervalMs);
    return function stop() { clearInterval(timer); };
  }

  PSU.initTile = function (scope, config) {
    Object.assign(cfg, config || {});
    scope = scope.closest('tbody') || scope; /* the header and quick links live outside the body cell */
    poll(scope, 15000);
    var refresh = scope.querySelector('[data-action="refresh"]');
    if (refresh) { refresh.addEventListener('click', function (e) { e.preventDefault(); poll(scope, 15000); }); }
  };

  /* ------------------------------------------------------------- tool page ---- */

  /* The selected tab is kept in the URL hash. "sessions" is the old name of the Seats tab. Returns show(id) for the links that
     jump to a tab (data-goto). */
  var TAB_ALIAS = { sessions: 'seats' };
  function initTabs(scope, onShow) {
    var tabs = scope.querySelectorAll('[role="tab"]');
    var known = Array.prototype.map.call(tabs, function (t) { return t.getAttribute('data-tab'); });
    function show(id, focus) {
      for (var i = 0; i < tabs.length; i++) {
        var on = tabs[i].getAttribute('data-tab') === id;
        tabs[i].setAttribute('aria-selected', on ? 'true' : 'false');
        tabs[i].tabIndex = on ? 0 : -1;
        var panel = scope.querySelector('#' + tabs[i].getAttribute('aria-controls'));
        if (panel) { panel.hidden = !on; }
        if (on && focus) { tabs[i].focus(); }
      }
      if (onShow) { onShow(id); }
      try { history.replaceState(null, '', '#' + id); } catch (e) { /* ignore */ }
    }
    for (var i = 0; i < tabs.length; i++) {
      (function (tab, index) {
        tab.addEventListener('click', function () { show(tab.getAttribute('data-tab'), false); });
        tab.addEventListener('keydown', function (e) {
          var next = e.key === 'ArrowRight' ? index + 1 : (e.key === 'ArrowLeft' ? index - 1 : null);
          if (next !== null) { e.preventDefault(); show(tabs[(next + tabs.length) % tabs.length].getAttribute('data-tab'), true); }
        });
      })(tabs[i], i);
    }
    var jumps = scope.querySelectorAll('[data-goto]');
    for (var j = 0; j < jumps.length; j++) {
      jumps[j].addEventListener('click', function (e) { e.preventDefault(); show(this.getAttribute('data-goto'), false); });
    }
    function fromHash() {
      var wanted = (location.hash || '').replace('#', '');
      wanted = TAB_ALIAS[wanted] || wanted;
      return known.indexOf(wanted) !== -1 ? wanted : known[0];
    }
    window.addEventListener('hashchange', function () { show(fromHash(), false); });
    show(fromHash(), false);
    return show;
  }

  function notify(scope, kind, text) {
    var box = scope.querySelector('[data-bind="notice"]');
    if (!box) { return; }
    box.className = 'psu-banner ' + kind;
    box.textContent = text;
    box.hidden = !text;
  }

  PSU.confirmAction = function (verb, subject, label, opts) {
    var phrase = PSU.confirmPhrase(verb, subject);
    if (['stop', 'play_stop', 'workloads_stop', 'workload_stop'].includes(verb)) {
      // The API still checks the exact stop target. Only an explicit click supplies its confirmation.
      return PSU.confirm({ title: label + '?', body: opts.body, danger: true, button: verb === 'workloads_stop' ? 'Stop all' : 'Stop' })
        .then(function (answer) { return answer === null ? null : phrase; });
    }
    if (!phrase && !opts.alwaysConfirm) { return Promise.resolve(''); }
    return PSU.confirm({ title: label, body: opts.body, phrase: phrase, danger: !!opts.danger, button: label });
  };

  function runAction(scope, label, action, fields, phraseSubject, opts) {
    return PSU.confirmAction(opts.phraseAction || action, phraseSubject, label, opts).then(function (confirmation) {
      if (confirmation === null) { return; }
      notify(scope, 'ok', label + '...');
      var f = Object.assign({}, fields);
      if (confirmation) { f.confirm = confirmation; }
      /* the button is off from here on, before the request is even sent */
      if (opts.pending) { scope.dispatchEvent(new CustomEvent('psu:pending', { detail: { key: opts.pending, on: true } })); }
      if (opts.onSend) { opts.onSend(); }
      return PSU.post(action, f).then(function (resp) {
        var said = resp.ok && opts.done ? opts.done(resp) : null; /* an action that has more to say than "completed" */
        if (said) { notify(scope, said.kind, said.text); }
        else { notify(scope, resp.ok ? 'ok' : 'crit', resp.ok ? (action === 'play_start' ? 'Start angefordert · Fortschritt siehe Play' : label + ' completed.') : PSU.errorText(resp)); }
        /* a refused or failed request changes no state: nothing to wait for, the button is free again */
        if (opts.pending && !resp.ok) { scope.dispatchEvent(new CustomEvent('psu:pending', { detail: { key: opts.pending, on: false } })); }
        if (opts.onFail && !resp.ok) { opts.onFail(); }
        scope.dispatchEvent(new CustomEvent('psu:refresh'));
      });
    });
  }

  function renderBundles(scope, listResp, status) {
    var body = scope.querySelector('[data-bind="bundles"]');
    if (!body) { return; }
    body.textContent = '';
    var rows = (listResp.ok ? listResp.data : []).slice().sort(function (a, b) { return (b.current ? 1 : 0) - (a.current ? 1 : 0); });
    if (!rows.length) {
      body.appendChild(h('tr', {}, [h('td', { colspan: '5', class: 'psu-muted', text: 'No runtime bundle is staged on the flash drive.' })]));
    }
    var locked = !status || status.release_gate === 'closed';
    rows.forEach(function (b) {
      var role = b.current ? h('span', { class: 'psu-pill ok', text: 'active' }) : (b.previous ? h('span', { class: 'psu-pill muted', text: 'previous' }) : h('span', { class: 'psu-muted', text: 'staged' }));
      var btn = h('button', { type: 'button', class: 'psu-btn', text: 'Activate' });
      /* an owner build activates a bundle only as part of starting a session */
      btn.disabled = locked || b.current || !b.has_archive || !b.has_signature || (status && status.approval_mode === 'owner');
      btn.addEventListener('click', function () {
        runAction(scope, 'Activate bundle', 'activate', { sha: b.sha }, b.sha, {
          danger: true, body: 'Switch the runtime to version ' + b.version + ' (' + b.sha.slice(0, 8) + '). The service restarts if it is running and rolls back automatically if the health check fails.' });
      });
      body.appendChild(h('tr', {}, [
        h('td', { 'data-label': 'Version', text: b.version }),
        h('td', { 'data-label': 'Incus', text: b.incus_version }),
        h('td', { 'data-label': 'Bundle' }, [h('code', { text: b.sha.slice(0, 12) })]),
        h('td', { 'data-label': 'Role' }, [role]),
        h('td', {}, [btn])
      ]));
    });
  }

  PSU.initTool = function (scope, config) {
    Object.assign(cfg, config || {});
    var logState = { which: 'controller', lines: '200' };
    var lastStatus = null;
    var lastPlay = null;
    var lastWorkloads = null;
    var lastIncus = null;
    var pending = {};
    var rowPending = {};
    var extending = false;
    var lastBoard = null, boardAsked = 0, boardWaiting = 0, boardPending = null;
    var removing = {};

    var phaseLog = '', phaseBusy = false;
    function showPhase() {
      var action = pending.start ? 'start' : pending.stop ? 'stop' : '';
      var phase = PSU.playPhase(lastPlay, action, phaseLog);
      each('[data-bind="phase"]', function (box) {
        box.hidden = !phase || (phase[0] === 5 && !!box.closest('#psu-p-overview'));
        if (!phase) { return; }
        var bar = box.querySelector('progress'), label = box.querySelector('span');
        var msg = (phase[0] > 0 ? phase[0] + '/5 · ' : '') + phase[1];
        if (label.textContent !== msg) { label.textContent = msg; }
        box.classList.toggle('is-error', phase[0] === 0);
        bar.hidden = phase[0] === 0;
        if (phase[0] > 0) { bar.value = phase[0]; } else { bar.removeAttribute('value'); }
      });
    }
    function checkPhase() {
      var state = PSU.playState(lastPlay);
      if (document.hidden || phaseBusy || (!pending.start && !pending.stop && state !== 'busy' && state !== 'running' && state !== 'needs-recovery')) { return; }
      phaseBusy = true;
      var logs = state === 'running' ? Promise.resolve(null) : PSU.api('logs', {which: 'controller', lines: 60});
      Promise.all([PSU.api('play'), logs]).then(function (r) {
        if (r[1] && r[1].ok) {
          var lines = String(r[1].data).split('\n');
          phaseLog = lines.filter(function (line) {
            return !pending.start || Date.parse(line.split(' ')[0]) >= pending.start - 2000;
          }).join('\n');
        }
        if (r[0].ok) {
          lastPlay = r[0];
          pending = PSU.settlePending(pending, lastPlay, Date.now());
          paintPlay(scope, lastPlay);
          applyLocks();
          syncSeats();
        }
        showPhase();
      }).finally(function () { phaseBusy = false; });
    }
    setInterval(checkPhase, 4000);

    function refreshAll() {
      Promise.all([PSU.api('status'), PSU.api('metrics'), PSU.api('list'), PSU.api('play'), PSU.api('workloads'), PSU.api('incus'), PSU.api('gpu')]).then(function (r) {
        if (r[0].ok) { lastStatus = r[0].data; paintStatus(scope, lastStatus); cfg.gate = lastStatus.release_gate; applyLocks(); }
        else { paintStatus(scope, null); }
        if (r[1].ok) { paintMetrics(scope, r[1].data); }
        lastPlay = r[3];
        lastWorkloads = r[4];
        pending = PSU.settlePending(pending, lastPlay, Date.now());
        renderBundles(scope, r[2], lastStatus);
        paintPlay(scope, r[3]);
        showPhase();
        paintWorkloads(scope, r[4]);
        lastIncus = r[5];
        paintGpu(scope, r[6]);
        paintTable();
        applyLocks();
        syncSeats();
      });
      refreshBoard();
    }

    /* On its own: the controller asks the board itself, which can take seconds when that is unwell, and the other cards must not
       wait for it. */
    function refreshBoard() {
      var asked = Date.now();
      boardWaiting++;
      PSU.api('board').then(function (resp) {
        boardWaiting--;
        if (asked < boardAsked) { return; } /* a later question was answered first */
        var turnedOn = !!boardPending && boardPending.key === 'on' && !!boardPending.done;
        boardAsked = asked;
        lastBoard = resp;
        boardPending = PSU.settleBoard(boardPending, asked);
        showBoard();
        if (invite) { watchDevices(); }
        else if (turnedOn && !boardPending) { offerConnect(); }
      });
    }

    function showBoard() {
      paintBoard(scope, lastBoard, PSU.boardButtons(lastStatus, lastBoard, boardPending), removing, removeDevice);
    }

    function removeDevice(device) {
      runAction(scope, 'Remove device', 'board_disconnect', { id: device.id }, '', { alwaysConfirm: true, danger: true,
        body: device.name + ' loses its access to the phone board. To connect it again, it needs a new code.',
        onSend: function () { removing[device.id] = true; showBoard(); },
        onFail: function () { delete removing[device.id]; showBoard(); },
        done: function () { return { kind: 'ok', text: device.name + ' is no longer connected.' }; } });
    }

    /* ---- the dialog "Connect a device". It shows one code at a time, and nothing of that stays in the page when it is closed.
       invite is there while it is open: the devices that were connected before, and when the code on show ends (0 = there is
       none), as this browser's clock runs on from the answer. */
    var connect = scope.querySelector('[data-bind="connect"]');
    var invite = null, inviteTimer = null;

    function part(name) { return connect.querySelector('[data-bind="connect-' + name + '"]'); }

    /* text is what there is to say, again the label of the button for another code ('' = not now), code a checked invitation or null. */
    function paintConnect(text, again, code) {
      var side = code ? code.size + 8 : 0; /* with 4 modules of white on each side, or no camera finds it */
      part('text').textContent = text;
      part('note').textContent = invite ? PSU.boardView(lastBoard).note : '';
      part('invitation').hidden = !code;
      part('qr').setAttribute('viewBox', '-4 -4 ' + side + ' ' + side);
      part('qr').querySelector('path').setAttribute('d', code ? code.path : '');
      part('address').textContent = code ? code.address : '';
      part('code').textContent = code ? code.code : '';
      part('here').hidden = !code;
      if (code) { part('here').setAttribute('href', code.url); } else { part('here').removeAttribute('href'); }
      part('again').hidden = !again;
      part('again').textContent = again;
    }

    function startInvite() {
      invite = { known: PSU.boardView(lastBoard).devices.map(function (d) { return d.id; }), ends: 0 };
      return invite;
    }

    function askForCode() {
      var mine = startInvite();
      paintConnect('Getting a code\u2026', '', null);
      PSU.post('board_invite').then(function (resp) {
        if (invite !== mine) { return; } /* closed in the meantime */
        var code = PSU.boardInvitation(resp), said = lastWord(resp);
        if (!code) { paintConnect(said ? said + '.' : PSU.errorText(resp), 'Try again', null); return; }
        mine.ends = Date.now() + 1000 * code.left;
        paintConnect('Scan this with the camera of your phone:', '', code);
        tickConnect();
      });
    }

    function tickConnect() {
      if (!invite || !invite.ends) { return; }
      var left = Math.round((invite.ends - Date.now()) / 1000);
      if (left <= 0) {
        invite.ends = 0;
        paintConnect('This code is no longer valid.', 'New code', null);
        return;
      }
      part('left').textContent = Math.floor(left / 60) + ':' + ('0' + left % 60).slice(-2);
      if (left % 3 === 0 && !boardWaiting && !document.hidden) { refreshBoard(); } /* the 20 s of the other cards would be a long wait */
    }

    /* A device that was not there before is the one that just used the code. */
    function watchDevices() {
      var view = PSU.boardView(lastBoard), known = invite.known;
      var fresh = view.devices.filter(function (d) { return known.indexOf(d.id) === -1; })[0];
      if (fresh) {
        startInvite();
        paintConnect(fresh.name + ' is connected. On a phone, choose Add to Home screen in the menu of the browser; the board then opens ' +
          'like an app.', 'Connect another device', null);
      } else if (lastBoard.ok && !view.url && invite.ends) {
        invite.ends = 0;
        paintConnect('The phone board cannot be reached at the moment.', 'Try again', null);
      }
    }

    function openConnect() {
      connect.showModal();
      inviteTimer = setInterval(tickConnect, 1000);
      askForCode();
    }

    /* After Turn on this is the next step, unless a device is connected already or something else has been opened meanwhile. */
    function offerConnect() {
      var view = PSU.boardView(lastBoard);
      if (view.url && !view.devices.length && !scope.querySelector('dialog[open]')) { openConnect(); }
    }

    function showExtend() {
      var allowed = PSU.extendAllowed(lastStatus, lastPlay);
      each('[data-bind="play-extend"]', function (row) { row.hidden = !allowed; });
      each('[data-do="play-extend"]', function (b) { b.disabled = !allowed || extending || !!pending.stop; });
    }

    function paintTable() {
      rowPending = PSU.settleRowPending(rowPending, PSU.incusRows(lastIncus), Date.now());
      paintIncus(scope, lastIncus, lastStatus, rowPending, onContainer);
    }

    /* The dialog names the container. Seats are managed by polyseatd. */
    function onContainer(action, row) {
      if (rowPending[row.name]) { return; }
      var fields = { name: row.name };
      var mark = { on: function () { rowPending[row.name] = { action: action, from: row.status, since: Date.now() }; paintTable(); },
                   off: function () { delete rowPending[row.name]; paintTable(); } };
      if (action === 'start') {
        runAction(scope, 'Start ' + row.name, 'workload_start', fields, row.name, { alwaysConfirm: true, onSend: mark.on, onFail: mark.off,
          body: 'Start the container ' + row.name + '. It is checked against the Incus policy first.' });
      } else {
        runAction(scope, 'Stop ' + row.name, 'workload_stop', fields, row.name, { danger: true, onSend: mark.on, onFail: mark.off,
          body: 'Services in this container will be unavailable until you start it again. Shutdown can take up to 2 minutes.' });
      }
    }

    function each(selector, fn) {
      var nodes = scope.querySelectorAll(selector);
      for (var i = 0; i < nodes.length; i++) { fn(nodes[i]); }
    }

    /* Keep the frame across tab switches and failed polls so uploads and pairing survive a temporary status outage. */
    var currentTab = '';
    var frameOn = false;
    function syncSeats() {
      var frame = scope.querySelector('[data-bind="seats-frame"]');
      if (!frame) { return; }
      var state = PSU.playState(lastPlay);
      var running = state === 'running' && !!(lastPlay.data && lastPlay.data.alive);
      var want = running && currentTab === 'seats';
      if (want && !frameOn) { frame.src = cfg.seats; frameOn = true; }
      if ((state === 'idle' || state === 'needs-recovery') && frameOn) { frame.removeAttribute('src'); frameOn = false; }
      frame.hidden = !frameOn;
      each('[data-bind="seats-empty"]', function (el) { el.hidden = running || frameOn; });
      each('[data-action="seats-reload"]', function (el) { el.hidden = !frameOn; });
    }

    function applyLocks() {
      var locked = !lastStatus || lastStatus.release_gate === 'closed';
      var banner = scope.querySelector('[data-bind="gate-banner"]');
      if (banner) { banner.hidden = !locked; }
      showExtend();
      showBoard();
      var state = lastStatus && lastStatus.state;
      /* In an owner build a session is started from the Polyseat card; the service itself is not started on its own. */
      var owner = !!lastStatus && lastStatus.approval_mode === 'owner';
      var map = { start: state === 'ACTIVE' && !owner, stop: state === 'RUNNING', restart: state === 'RUNNING' && !owner,
                  rollback: state === 'RUNNING' || state === 'ACTIVE', recover: state === 'JOURNAL_PENDING' };
      Object.keys(map).forEach(function (k) {
        each('[data-do="' + k + '"]', function (b) { b.disabled = locked || !map[k]; });
      });
      var play = PSU.playButtons(lastStatus, lastPlay);
      Object.keys(play).forEach(function (k) {
        each('[data-do="play-' + k + '"]', function (b) {
          if (k === 'start' || k === 'stop') {
            var view = PSU.playButtonView(k, play[k], pending);
            b.disabled = view.disabled;
            b.hidden = k === 'start' ? play.stop || play.recover || (!!pending.start && b.dataset.gpu === 'intel')
                                     : !play.stop && !pending.stop;
            b.textContent = k === 'start' && b.dataset.gpu === 'intel' && !pending.start ? 'Intel iGPU debug' : view.text;
          } else {
            b.disabled = !play[k];
          }
        });
      });
      /* an owner build has no service of its own to start, restart or stop: the Polyseat and Workloads cards are the controls */
      var svc = scope.querySelector('[data-bind="service-actions"]');
      if (svc) { svc.hidden = owner; }
      var note = scope.querySelector('[data-bind="service-note"]');
      if (note) { note.hidden = !owner; }
      /* Wiederherstellen exists on the card only while an abnormal end needs it */
      each('[data-do="play-recover"]', function (rec) { rec.hidden = !play.recover; });
      var wl = PSU.workloadsButtons(lastStatus, lastWorkloads);
      Object.keys(wl).forEach(function (k) {
        each('[data-do="workloads-' + k + '"]', function (b) {
          b.disabled = !wl[k];
          b.hidden = k === 'start' ? wl.stop : !wl.stop;
        });
      });
    }

    function loadLogs() {
      var pre = scope.querySelector('[data-bind="log"]');
      PSU.api('logs', logState).then(function (resp) {
        pre.textContent = '';
        if (!resp.ok) { pre.textContent = PSU.errorText(resp); return; }
        var lines = String(resp.data).split('\n');
        if (lines[lines.length - 1] === '') { lines.pop(); }
        if (!lines.length) { pre.textContent = '(empty)'; return; }
        lines.forEach(function (line) {
          pre.appendChild(h('span', { class: PSU.classifyLogLine(line), text: line + '\n' }));
        });
        pre.scrollTop = pre.scrollHeight;
      });
    }

    function loadDiag() {
      var pre = scope.querySelector('[data-bind="diag"]');
      pre.textContent = 'Collecting...';
      PSU.api('diag').then(function (resp) { pre.textContent = resp.ok ? resp.data : PSU.errorText(resp); });
    }

    scope.addEventListener('psu:refresh', function () { setTimeout(refreshAll, 400); });
    scope.addEventListener('psu:pending', function (e) {
      var d = e.detail || {};
      var next = Object.assign({}, pending);
      if (d.on) { next[d.key] = Date.now(); } else { delete next[d.key]; }
      pending = next;
      phaseLog = "";
      showPhase();
      applyLocks();
    });
    initTabs(scope, function (id) { currentTab = id; if (id === 'logs') { loadLogs(); } syncSeats(); });
    var reload = scope.querySelector('[data-action="seats-reload"]');
    if (reload) { reload.addEventListener('click', function () {
      var frame = scope.querySelector('[data-bind="seats-frame"]');
      if (frame && frameOn) { frame.src = cfg.seats; }
    }); }

    function on(selector, fn) { each(selector, function (b) { b.addEventListener('click', fn); }); }

    var service = {
      start: ['Start service', {}, { body: 'Start the Polyseat/Incus daemon.', alwaysConfirm: false }],
      stop: ['Stop service', {}, { danger: true, body: 'Gracefully stop all instances and the daemon.' }],
      restart: ['Restart service', {}, { danger: true, body: 'Restart the daemon. Running containers keep running.' }]
    };
    Object.keys(service).forEach(function (k) {
      var b = scope.querySelector('[data-do="' + k + '"]');
      if (b) { b.addEventListener('click', function () {
        var s = service[k];
        runAction(scope, s[0], 'service', { 'do': k }, '', Object.assign({ phraseAction: k }, s[2]));
      }); }
    });
    on('[data-do="play-start"]', function () {
      if (pending.start) { return; }
      var intel = this.dataset.gpu === 'intel';
      runAction(scope, intel ? 'Start Intel iGPU debug session' : 'Start play session', 'play_start', intel ? {gpu: 'intel'} : {}, '', {
        alwaysConfirm: true, pending: 'start',
        body: intel ? 'Start your seats on the Intel iGPU. The RTX stays available to local AI. Connect with Moonlight as usual.' :
          'Verify the runtime, seat image and daemon on the flash drive, stage them and start a play session. ' +
          'This takes up to a minute; the session ends by itself after the configured length.' });
    });
    on('[data-do="play-stop"]', function () {
      if (pending.stop) { return; }
      runAction(scope, 'Stop play session', 'play_stop', {}, '', { danger: true, pending: 'stop',
        body: 'All players will be disconnected and the seats will shut down. Workload containers keep running.' });
    });
    on('[data-do="play-recover"]', function () {
      runAction(scope, 'Wiederherstellen', 'play_recover', {}, '', { danger: true,
        body: 'Die letzte Session wurde nicht sauber beendet. Zuerst wird geprüft, dass nichts mehr läuft (kein incusd, kein polyseatd, ' +
          'kein Prozess in einem Seat oder in den Polyseat-cgroups, keine Mounts unter dem Datenverzeichnis) und dass keine Instanz ' +
          'automatisch startet. Erst danach wird der Host aus den Aufzeichnungen zurückgesetzt (Konsole, SysRq, CPU-Energieprofil, udev) ' +
          'und der saubere Stopp für Incus eingetragen. Schlägt eine Prüfung fehl, bleibt alles unverändert.' });
    });
    /* No dialog: it takes nothing away, and Stop ends the session at any time. */
    on('[data-do="play-extend"]', function () {
      function busy(value) { extending = value; showExtend(); }
      if (extending) { return; }
      busy(true); /* at once, not when it is sent: a second click would add the same time again */
      runAction(scope, 'Extend by ' + this.textContent.replace('+', ''), 'play_extend', { minutes: this.dataset.minutes }, '', {
        onFail: function () { busy(false); }, done: function (resp) { busy(false); return PSU.extendDone(resp); } });
    });
    function switchBoard(key, label, danger, body) {
      if (boardPending) { return; }
      runAction(scope, label, 'board_' + key, {}, '', { alwaysConfirm: true, danger: danger, body: body,
        onSend: function () { boardPending = { key: key, since: Date.now(), done: 0 }; showBoard(); },
        onFail: function () { boardPending = null; showBoard(); },
        done: function (resp) { if (boardPending) { boardPending.done = Date.now(); } return PSU.boardDone(resp); } });
    }
    on('[data-do="board-on"]', function () {
      switchBoard('on', 'Turn on the phone board', false, 'Starts the phone board on one port of this server\'s LAN address, encrypted with this ' +
        'server\'s certificate. It answers in your own network only, and only devices that you connect with a one-time code get in. It starts by ' +
        'itself with the array until you turn it off.');
    });
    on('[data-do="board-off"]', function () {
      switchBoard('off', 'Turn off the phone board', true, 'No device can reach it until you turn it on again. Its settings and the connected ' +
        'devices stay, and a running session goes on.');
    });
    on('[data-do="board-connect"]', openConnect);
    on('[data-bind="connect-again"]', askForCode);
    on('[data-do="connect-close"]', function () { connect.close(); });
    connect.addEventListener('close', function () { clearInterval(inviteTimer); invite = null; paintConnect('', '', null); });
    on('[data-do="workloads-start"]', function () {
      runAction(scope, 'Start workloads', 'workloads_start', {}, '', { alwaysConfirm: true,
        body: 'Start the permanent workloads daemon. Its containers that are set to autostart start with it; nothing else changes.' });
    });
    on('[data-do="workloads-stop"]', function () {
      runAction(scope, 'Stop all workloads', 'workloads_stop', {}, '', { danger: true,
        body: 'This shuts down every workload container and the daemon. Services will go offline. Allow up to 2 minutes per container.' });
    });
    var rb = scope.querySelector('[data-do="rollback"]');
    if (rb) { rb.addEventListener('click', function () { runAction(scope, 'Roll back', 'rollback', {}, '', { danger: true, body: 'Return to the previous runtime bundle.' }); }); }
    var rc = scope.querySelector('[data-do="recover"]');
    if (rc) { rc.addEventListener('click', function () { runAction(scope, 'Recover', 'recover', {}, '', { danger: true, body: 'Finish or revert the interrupted update; the previous bundle is restored.' }); }); }

    var sel = scope.querySelector('[data-bind="log-which"]');
    var num = scope.querySelector('[data-bind="log-lines"]');
    if (sel) { sel.addEventListener('change', function () { logState.which = sel.value; loadLogs(); }); }
    if (num) { num.addEventListener('change', function () { logState.lines = num.value; loadLogs(); }); }
    var lr = scope.querySelector('[data-action="logs-refresh"]');
    if (lr) { lr.addEventListener('click', loadLogs); }
    var dr = scope.querySelector('[data-action="diag-run"]');
    if (dr) { dr.addEventListener('click', loadDiag); }
    var cp = scope.querySelector('[data-action="diag-copy"]');
    if (cp) { cp.addEventListener('click', function () {
      var text = scope.querySelector('[data-bind="diag"]').textContent;
      if (navigator.clipboard) { navigator.clipboard.writeText(text); }
    }); }

    refreshAll();
    setInterval(function () { if (!document.hidden) { refreshAll(); } }, 20000);
  };

  /* --------------------------------------------------------------- settings ---- */

  PSU.initSettings = function (scope, config) {
    Object.assign(cfg, config || {});
    var schema = (config && config.schema) || {};
    var form = scope.querySelector('form');
    var applyBtn = scope.querySelector('[data-action="apply"]');
    var resetBtn = scope.querySelector('[data-action="reset"]');
    var fields = Array.prototype.slice.call(form.querySelectorAll('[data-key]'));
    var initial = {};
    fields.forEach(function (f) { initial[f.getAttribute('data-key')] = f.value; });

    function fieldError(f, text) {
      var row = f.closest('.psu-field');
      var old = row.querySelector('.psu-err');
      if (old) { old.remove(); }
      if (text) { row.appendChild(h('div', { class: 'psu-err', role: 'alert', text: text })); }
    }

    function refresh() {
      var dirty = false, valid = true;
      fields.forEach(function (f) {
        var key = f.getAttribute('data-key');
        var changed = f.value !== initial[key];
        var label = f.closest('.psu-field').querySelector('label');
        if (label) { label.classList.toggle('psu-dirty', changed); }
        dirty = dirty || changed;
        var ok = PSU.validateSetting(schema[key], f.value);
        fieldError(f, ok ? '' : 'Invalid value.');
        valid = valid && ok;
      });
      applyBtn.disabled = cfg.gate === 'closed' || !dirty || !valid;
      setText(scope, 'dirty-note', dirty ? 'Unsaved changes' : '');
    }

    fields.forEach(function (f) { f.addEventListener('input', refresh); f.addEventListener('change', refresh); });

    initTabs(scope, null);

    resetBtn.addEventListener('click', function () {
      fields.forEach(function (f) {
        var key = f.getAttribute('data-key');
        if (!f.disabled) { f.value = schema[key].default; }
      });
      refresh();
      notify(scope, 'warn', 'Defaults filled in. Nothing is saved until you click Apply.');
    });

    applyBtn.addEventListener('click', function () {
      var changed = {};
      fields.forEach(function (f) { if (f.value !== initial[f.getAttribute('data-key')]) { changed[f.getAttribute('data-key')] = f.value; } });
      applyBtn.disabled = true;
      PSU.post('config_apply', changed).then(function (resp) {
        if (resp.ok) {
          Object.keys(changed).forEach(function (k) { initial[k] = changed[k]; });
          notify(scope, 'ok', 'Settings saved. They take effect the next time the service starts.');
        } else {
          notify(scope, 'crit', PSU.errorText(resp));
        }
        refresh();
      });
    });

    PSU.api('status').then(function (r) {
      if (r.ok) {
        cfg.gate = r.data.release_gate;
        var running = r.data.state === 'RUNNING';
        fields.forEach(function (f) {
          var rule = schema[f.getAttribute('data-key')];
          if (running && rule && rule.locked_while_running) {
            f.disabled = true;
            f.title = 'Stop the service to change this setting.';
          }
        });
        var lock = scope.querySelector('[data-bind="gate-banner"]');
        if (lock) { lock.hidden = cfg.gate !== 'closed'; }
      }
      refresh();
    });
    refresh();
  };

  root.PSU = PSU;
  if (typeof module !== 'undefined' && module.exports) { module.exports = PSU; }
})(typeof window !== 'undefined' ? window : globalThis);
