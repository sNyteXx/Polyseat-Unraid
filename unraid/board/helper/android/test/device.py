"""The app on an Android, between a board and a Moonlight that are made up.

device-test.sh builds what this needs and calls it. The tests build on each other and leave the device the way the next
one wants it: connected, unlocked, with the home screen in front.
"""

import email.utils
import http.server
import itertools
import json
import os
import re
import select
import ssl
import subprocess
import sys
import threading
import time
import urllib.parse
import xml.etree.ElementTree

WORK, ONLY = sys.argv[1], sys.argv[2] if len(sys.argv) > 2 else ''
SERIAL = os.environ.get('ANDROID_SERIAL', '')
APP, MOONLIGHT, ARTEMIS = 'polyseat.helper', 'com.limelight', 'com.limelight.noir'
KEY, CODE, PORT = 'K' * 42 + '_', 'ABCD2345', 28443
# How an emulator calls the machine that it runs on.
ADDRESS = f'https://10.0.2.2:{PORT}'
HOST = '2B6A1C0E-0000-4000-8000-0123456789ab'
OVERLAY = 'Über anderen Apps einblenden'
# With this name the fake Moonlight wants to go on in a small window when its user leaves.
SMALL = 'Small window'


class Failed(Exception):
    pass


def check(what, seen=None):
    if not what:
        raise Failed(f'this is not what should be there: {seen!r}')


def soon(seconds, what, look):
    """Looks again and again until there is something to see."""
    end = time.monotonic() + seconds
    while True:
        seen = look()
        if seen:
            return seen
        if time.monotonic() > end:
            raise Failed(f'not within {seconds} s: {what}')
        time.sleep(0.2)


# ------------------------------------------------------- The board


class Board:
    """Hands an order to the question that is open, or to the next one, and waits 20 s for the answer."""

    def __init__(self):
        self.lock = threading.Condition()
        self.ids = itertools.count(1)
        self.key = self.order = self.open = self.answer = self.hello = None
        self.questions = self.hellos = 0
        self.joined = []
        self.age = 0  # How long an order has been on its way, by the clock of the board.
        self.dates = True
        self.start()

    def start(self):
        board = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def reply(self, status, answer=None, age=0):
                body = b'' if answer is None else json.dumps(answer).encode()
                self.send_response_only(status)
                if board.dates:
                    self.send_header('Date', email.utils.formatdate(time.time() - age, usegmt=True))
                if status != 204:
                    self.send_header('Content-Length', str(len(body)))
                self.send_header('Connection', 'close')
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                board.serve(self, None)

            def do_POST(self):
                board.serve(self, json.loads(self.rfile.read(int(self.headers['Content-Length']))))

            def log_message(self, *args):
                pass

        class Server(http.server.ThreadingHTTPServer):
            daemon_threads = allow_reuse_address = True

            def handle_error(self, request, client):
                """Somebody has hung up."""

        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(f'{WORK}/board.pem', f'{WORK}/board.key')
        self.server = Server(('127.0.0.1', PORT), Handler)
        self.server.socket = context.wrap_socket(self.server.socket, server_side=True, do_handshake_on_connect=False)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def stop(self):
        self.server.shutdown()
        self.server.server_close()
        with self.lock:
            self.open = None
            self.lock.notify_all()

    def serve(self, request, body):
        url = urllib.parse.urlsplit(request.path)
        what = url.path.removeprefix('/api/helper/')
        if what == 'join':
            self.joined.append(body)
            if body != {'code': CODE}:
                return request.reply(403, {'error': 'Diesen Code gibt es nicht'})
            self.key = KEY
            return request.reply(200, {'key': KEY, 'name': 'Tablet'})
        if self.key is None or request.headers['Authorization'] != f'Bearer {self.key}':
            return request.reply(401, {'error': 'Wer bist du'})
        with self.lock:
            if what == 'hello':
                self.hello = body
                self.hellos += 1
            elif what == 'done':
                self.answer = body
            if what != 'next':
                self.lock.notify_all()
                return request.reply(204)
            check(url.query == 'v=1&wait=540', url.query)
            self.questions += 1
            me = self.open = object()
            self.lock.notify_all()
            self.lock.wait_for(lambda: self.order or self.open is not me, 540)
            # While it waits, the helper says nothing. If there is something to read, it has hung up, and an order that
            # went out here would be lost. It stays for the question that comes next.
            if self.open is not me or select.select([request.connection], [], [], 0)[0]:
                return request.connection.close()
            order, self.order, self.open = self.order, None, None
            return request.reply(200, order, self.age)

    def ask(self, cmd, app='Desktop', number=881448767):
        """Returns the answer, and after how many seconds it came."""
        order = {'id': str(next(self.ids)), 'cmd': cmd}
        if cmd == 'open':
            order |= {'host': '192.0.2.10', 'app': app, 'uuid': HOST, 'app_id': number}
        begin = time.monotonic()
        with self.lock:
            self.order, self.answer = order, None
            self.lock.notify_all()
            if not self.lock.wait_for(lambda: self.answer, 20):
                self.order = None
                raise Failed('no answer within 20 s')
            check(self.answer.pop('id') == order['id'], self.answer)
            return self.answer, time.monotonic() - begin

    def is_asked(self, seconds=30):
        """Waits until a question is open, and returns how long that took."""
        begin = time.monotonic()
        with self.lock:
            if not self.lock.wait_for(lambda: self.open, seconds):
                raise Failed(f'no question within {seconds} s')
        return time.monotonic() - begin


# ------------------------------------------------------- The device


def adb(*args, seconds=120):
    call = subprocess.run(['adb', '-s', SERIAL, *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, timeout=seconds, check=False)
    return call.stdout.decode(errors='replace').strip()


def shell(command):
    return adb('shell', command)


def install(*args):
    said = adb('install', *args)
    check('Success' in said, said)


def nodes():
    """What is on the screen: the text of each thing, its class, and its middle."""
    dump = re.search('<hierarchy.*</hierarchy>', adb('exec-out', 'uiautomator dump /dev/tty 2>/dev/null'), re.S)
    if not dump:
        return []
    found = []
    for node in xml.etree.ElementTree.fromstring(dump.group()).iter('node'):
        left, top, right, bottom = map(int, re.findall(r'\d+', node.get('bounds')))
        found.append((node.get('text'), node.get('class'), ((left + right) // 2, (top + bottom) // 2)))
    return found


def screen():
    return {text: place for text, _, place in reversed(nodes()) if text}


def reads(part, seconds=10):
    """Waits until this can be read, and returns the whole of it."""
    return soon(seconds, f'"{part}" on the screen', lambda: next((t for t in screen() if part in t), None))


def fields():
    """Where something can be typed in."""
    return [place for _, kind, place in nodes() if kind == 'android.widget.EditText']


def tap(text):
    x, y = soon(10, f'"{text}" to tap on', lambda: screen().get(text))
    shell(f'input tap {x} {y}')


def in_front():
    """The activity that somebody would be using."""
    found = re.search(r'topResumedActivity=ActivityRecord\{\S+ \S+ (\S+)', shell('dumpsys activity activities'))
    return found.group(1) if found else ''


def shows(app, package=MOONLIGHT):
    """Waits until this Moonlight is in front with this stream."""
    soon(15, f'{package} with {app}', lambda: in_front().startswith(f'{package}/') and f'{app} is in front' in heard())


def heard():
    """What the fake Moonlight has written down since the last time that forget() was called."""
    lines = adb('logcat', '-d', '-v', 'raw', '-s', 'FakeMoonlight:I').splitlines()
    return [line for line in lines if not line.startswith('-----')]


def forget():
    adb('logcat', '-c')


def is_awake():
    return 'mWakefulness=Awake' in shell('dumpsys power')


def sleep():
    shell('input keyevent SLEEP')
    soon(10, 'the screen goes dark', lambda: not is_awake())
    # The keyguard comes a moment later.
    time.sleep(1.5)


def home():
    """Awake, unlocked, and nothing in front."""
    shell('input keyevent WAKEUP; wm dismiss-keyguard; input keyevent HOME')
    soon(20, 'the home screen', lambda: is_awake() and re.search('launcher|Launcher', in_front()))


def unlock():
    """The PIN takes a moment to appear."""
    time.sleep(1.5)
    shell('input text 1234; input keyevent ENTER')


def allow(yes=True):
    shell(f'appops set {APP} SYSTEM_ALERT_WINDOW {"allow" if yes else "deny"}')
    shell(f'dumpsys deviceidle whitelist {"+" if yes else "-"}{APP}')
    shell(f'pm {"grant" if yes else "revoke"} {APP} android.permission.POST_NOTIFICATIONS')


def link(code=CODE, board=ADDRESS):
    """What a browser does when somebody taps on the link."""
    address = urllib.parse.quote(board, safe='')
    shell('am start -a android.intent.action.VIEW -c android.intent.category.BROWSABLE '
          f"-d 'polyseat://join?board={address}&code={code}'")


def is_there():
    return 'OpenActivity' in shell('dumpsys activity activities')


def steps_aside():
    soon(10, 'the page of the helper goes away', lambda: not is_there())


def opened(board, app='Desktop', package=MOONLIGHT, number=881448767):
    """Has a stream opened and returns after how many seconds the board got its answer."""
    forget()
    answer, seconds = board.ask('open', app, number)
    check(answer == {'ok': True}, answer)
    shows(app, package)
    asked = [line for line in heard() if line.startswith('asked ')]
    check(asked == [f'asked {HOST} {number} {app}'], asked)
    steps_aside()
    return seconds


# ------------------------------------------------------- The tests

TESTS = []


def test(about):
    def add(run):
        TESTS.append((about, run))
        return run
    return add


@test('a link asks before it does anything, and then connects')
def joins(board):
    link()
    reads(f'10.0.2.2:{PORT}')
    time.sleep(1)
    check(not board.joined, board.joined)
    tap('Abbrechen')
    reads('Noch nicht verbunden')
    link(code='WRONG234')
    tap('Verbinden')
    reads('Diesen Code gibt es nicht')
    check(board.questions == 0, board.questions)
    link()
    tap('Verbinden')
    board.is_asked()
    check(board.joined == [{'code': 'WRONG234'}, {'code': CODE}], board.joined)
    reads('Verbunden')
    reads(f'Mit 10.0.2.2:{PORT}, seit ')
    release, model = shell('getprop ro.build.version.release'), shell('getprop ro.product.model')
    check(board.hello == {'v': 1, 'kind': 'android', 'model': model, 'system': release,
                          'moonlight': [f'{MOONLIGHT} 12.1'], 'missing': ['overlay', 'battery', 'notify']}, board.hello)
    # Connected already, and somebody opens another link.
    link(board='https://evil.example')
    reads(f'Die Verbindung mit 10.0.2.2:{PORT} endet damit.')
    tap('Abbrechen')
    check(len(board.joined) == 2, board.joined)


@test('without the permission it says which one it needs')
def needs(board):
    home()
    for cmd in 'open', 'leave':
        answer, _ = board.ask(cmd)
        check(answer['ok'] is False and OVERLAY in answer['error'], answer)
    allow()
    shell(f'am start -n {APP}/.MainActivity')
    soon(10, 'nothing is missing', lambda: board.hello['missing'] == [])
    board.is_asked()


@test('opens Moonlight over another app')
def opens(board):
    shell('am start -a android.settings.SETTINGS')
    return opened(board)


@test('a second order ends the first stream before it opens the next one')
def reopens(board):
    for first in 'Desktop', SMALL:
        opened(board, first)
        seconds = opened(board, 'Baldur\'s "Gate" 3 $(id)', number=2147483647)
        check(heard()[0] == f'{first} ends', heard())
    return seconds


@test('leaving ends the stream, and Moonlight does not think that its user has left')
def leaves(board):
    for app in 'Desktop', SMALL:
        opened(board, app)
        forget()
        answer, seconds = board.ask('leave')
        check(answer == {'ok': True}, answer)
        soon(10, 'the end of the stream', lambda: f'{app} ends' in heard())
        check(heard() == [f'{app} ends'], heard())
        check('launcher' in in_front().lower(), in_front())
    # The other way round, to see that this Moonlight does notice when its user leaves.
    for app, sign in ('Desktop', 'Desktop is left by its user'), (SMALL, f'{SMALL} is small'):
        opened(board, app)
        forget()
        shell('input keyevent HOME')
        soon(10, sign, lambda: sign in heard())
    shell(f'am force-stop {MOONLIGHT}')
    return seconds


@test('opens while the screen is off and the page is closed')
def wakes(board):
    home()
    for task in re.findall(rf'taskId=(\d+): {APP}/', shell('am stack list')):
        shell(f'am stack remove {task}')
    sleep()
    seconds = opened(board)
    check(is_awake())
    # With the screen off nobody can see the stream, so that is the end of it.
    forget()
    sleep()
    soon(10, 'the end of the stream', lambda: 'Desktop ends' in heard())
    answer, _ = board.ask('leave')
    check(answer == {'ok': True} and not is_awake(), answer)
    return seconds


@test('opens in deep sleep, and when Android thinks that nobody uses the app')
def dozes(board):
    home()
    shell('dumpsys battery unplug; am set-standby-bucket polyseat.helper restricted')
    try:
        sleep()
        said = shell('dumpsys deviceidle force-idle')
        check('forced in to deep idle' in said, said)
        time.sleep(5)
        seconds = opened(board)
    finally:
        shell('dumpsys deviceidle unforce; dumpsys battery reset; am set-standby-bucket polyseat.helper active')
    return seconds


@test('passes a lock that only wants to be swiped away')
def swipes(board):
    shell('locksettings set-disabled false')
    try:
        home()
        sleep()
        shell('input keyevent WAKEUP')
        soon(10, 'the keyguard', lambda: 'mKeyguardShowing=true' in shell('dumpsys activity activities'))
        sleep()
        return opened(board)
    finally:
        home()


@test('with a PIN it says so, and opens Moonlight as soon as somebody has unlocked the device')
def unlocks(board):
    shell('locksettings set-pin 1234')
    try:
        sleep()
        forget()
        answer, seconds = board.ask('open')
        check(answer == {'ok': True, 'locked': True}, answer)
        reads('Entsperren, dann geht das Bild auf')
        # Another order takes its place, and leaving calls it off.
        answer, _ = board.ask('open', 'Steam')
        check(answer == {'ok': True, 'locked': True}, answer)
        answer, _ = board.ask('leave')
        check(answer == {'ok': True}, answer)
        steps_aside()
        check(heard() == [], heard())
        answer, _ = board.ask('open', 'Steam')
        check(answer == {'ok': True, 'locked': True}, answer)
        tap('Entsperren')
        check(heard() == [], heard())
        unlock()
        shows('Steam')
        check(f'asked {HOST} 881448767 Steam' in heard(), heard())
        return seconds
    finally:
        shell('locksettings clear --old 1234; locksettings set-disabled true')


@test('gives up after two minutes, and finds the board again in the meantime')
def waits(board):
    shell('locksettings set-pin 1234')
    try:
        sleep()
        forget()
        begin = time.monotonic()
        answer, _ = board.ask('open')
        check(answer == {'ok': True, 'locked': True}, answer)
        reads('Entsperren')
        # Restarting the board takes a while. The helper tries after 2, 4, 8 and 16 s.
        board.stop()
        time.sleep(12)
        board.start()
        again = board.is_asked(60)
        check(is_there())
        while is_there():
            check(time.monotonic() - begin < 135, 'it is still there')
            time.sleep(1)
        check(time.monotonic() - begin > 115, time.monotonic() - begin)
        # Unlocked now, but nobody remembers what for.
        shell('input keyevent WAKEUP; wm dismiss-keyguard')
        unlock()
        time.sleep(4)
        check(heard() == [], heard())
        return again
    finally:
        shell('locksettings clear --old 1234; locksettings set-disabled true')
        home()


@test('does not open what is too old')
def refuses(board):
    home()
    forget()
    board.age = 30
    try:
        answer, seconds = board.ask('open')
    finally:
        board.age = 0
    check(answer == {'ok': False, 'error': 'Der Auftrag kam zu spät auf dem Gerät an'}, answer)
    check(heard() == [], heard())
    # A board that does not say what time it is gets on as well.
    board.dates = False
    board.stop()
    board.start()
    board.is_asked(60)
    opened(board)
    home()
    board.dates = True
    return seconds


@test('takes the Moonlight that was chosen, and ends the stream of the other one')
def chooses(board):
    install('-r', f'{WORK}/artemis.apk')
    soon(20, 'both', lambda: board.hello['moonlight'] == [f'{MOONLIGHT} 12.1', f'{ARTEMIS} 20.2.6'])
    opened(board)
    shell(f'am start -n {APP}/.MainActivity')
    reads('Womit es öffnet')
    tap('Fake Moonlight 20.2.6')
    soon(10, 'the other one first', lambda: board.hello['moonlight'][0] == f'{ARTEMIS} 20.2.6')
    # This one first, so that there is a stream of the other one to be ended.
    shell(f"am start -f 0x10008000 -n {MOONLIGHT}/.ShortcutTrampoline --es UUID x --es AppId 1 --es AppName Old")
    shows('Old')
    forget()
    seconds = opened(board, package=ARTEMIS)
    check(heard()[0] == 'Old ends', heard())
    adb('uninstall', ARTEMIS)
    soon(20, 'only one', lambda: board.hello['moonlight'] == [f'{MOONLIGHT} 12.1'])
    home()
    return seconds


@test('is there again when the network is')
def reconnects(board):
    shell('cmd connectivity airplane-mode enable')
    shell(f'am start -n {APP}/.MainActivity')
    # The log on the page also has the first half of it, and maybe from an earlier time.
    reads('Dieses Gerät hat kein Netz. Der Helfer versucht es weiter')
    # While the networks go one by one, it may have asked over the last of them.
    before = board.questions
    shell('cmd connectivity airplane-mode disable')
    begin = time.monotonic()
    soon(60, 'a new question', lambda: board.questions > before)
    seconds = time.monotonic() - begin
    reads(f'Mit 10.0.2.2:{PORT}, seit ')
    home()
    return seconds


@test('comes back after a crash')
def survives(board):
    before = board.questions
    shell(f'su 0 kill -9 $(pidof {APP})')
    begin = time.monotonic()
    soon(60, 'a new question', lambda: board.questions > before)
    return time.monotonic() - begin


@test('comes back when somebody has stopped it in the list of active apps')
def returns(board):
    # That spares its alarm. With a question open it is minutes away, but not while the board is looked for.
    board.stop()
    time.sleep(10)
    before = board.questions
    shell(f'su 0 am stop-app --user 0 {APP}')
    begin = time.monotonic()
    check(not shell(f'pidof {APP}'))
    board.start()
    soon(60, 'a new question', lambda: board.questions > before)
    return time.monotonic() - begin


@test('comes back after an update, without anybody opening it')
def updates(board):
    before = board.questions
    install('-r', f'{WORK}/helper.apk')
    begin = time.monotonic()
    soon(60, 'a new question', lambda: board.questions > before)
    return time.monotonic() - begin


@test('comes back after a restart of the device, without anybody opening it')
def restarts(board):
    adb('reboot')
    time.sleep(5)
    before = board.questions
    adb('wait-for-device', seconds=300)
    soon(300, 'Android', lambda: shell('getprop sys.boot_completed') == '1')
    begin = time.monotonic()
    soon(120, 'a new question', lambda: board.questions > before)
    seconds = time.monotonic() - begin
    home()
    opened(board)
    home()
    return seconds


@test('stops asking when its key is worth nothing any more')
def ends(board):
    board.key = 'x'
    answer = None
    try:
        answer = board.ask('leave')
    except Failed:
        pass
    # The answer to the order was refused, and that is what tells it.
    check(answer is None, answer)
    before = board.questions
    soon(20, 'the end of the service', lambda: 'HelperService' not in shell(f'dumpsys activity services {APP}'))
    shell(f'am start -n {APP}/.MainActivity')
    reads('Nicht mehr verbunden')
    reads('kennt dieses Gerät nicht mehr')
    time.sleep(5)
    check(board.questions == before, board.questions)
    check(KEY not in shell(f'su 0 cat /data/data/{APP}/no_backup/helper.json'))


@test('forgets everything when it is told to, and connects with what is typed by hand')
def parts(board):
    link()
    tap('Verbinden')
    board.is_asked()
    reads('Verbunden')
    shell('input swipe 700 800 700 100 300; input swipe 700 800 700 100 300')
    tap('Trennen')
    soon(10, 'the question', lambda: 'Danach braucht das Gerät einen neuen Link vom Board.' in screen())
    tap('Trennen')
    reads('Noch nicht verbunden')
    kept = json.loads(shell(f'su 0 cat /data/data/{APP}/no_backup/helper.json'))
    check(kept in ({}, {'moonlight': ARTEMIS}), kept)
    log = shell(f'su 0 cat /data/data/{APP}/no_backup/helper.log')
    check(KEY not in log and CODE not in log, log)
    before = len(board.joined)
    for address, code, says in (
            ('http://board.example', CODE, 'Die Adresse muss mit https:// anfangen'),
            (f'10.0.2.2:{PORT}', 'ABC', 'Der Code hat acht Buchstaben oder Ziffern'),
            (f'10.0.2.2:{PORT + 1}', CODE, 'Das Board antwortet nicht.'),
            (f'HTTPS://10.0.2.2:{PORT}/helper/android', 'abcd-2345', f'Mit 10.0.2.2:{PORT}, seit ')):
        for field, text in enumerate((address, code)):
            x, y = fields()[field]
            shell(f'input tap {x} {y}; input keycombination 113 29; input keyevent DEL; input text {text}')
        shell('input keyevent ENTER')
        reads(says, 15)
    check(board.joined[before:] == [{'code': CODE}], board.joined)
    board.is_asked()


def main():
    check(shell('getprop ro.boot.qemu') == '1' or shell('getprop ro.kernel.qemu') == '1',
          'an emulator, because this throws away the Moonlight that is installed there')
    adb('root')
    adb('wait-for-device')
    adb('logcat', '-G', '4M')
    shell('settings put system screen_off_timeout 1800000; svc power stayon false')
    shell('locksettings clear --old 1234; locksettings set-disabled true')
    for package in APP, MOONLIGHT, ARTEMIS:
        adb('uninstall', package)
    install(f'{WORK}/moonlight.apk')
    install(f'{WORK}/helper.apk')
    home()
    # Android lets only one tool do that at a time.
    check(nodes(), 'the screen, but it cannot be read. Another tool may hold on to it')
    board = Board()
    failed = 0
    if ONLY:
        # The first two lead to where all the others begin.
        joins(board)
        needs(board)
        home()
    for about, run in TESTS:
        if not re.search(ONLY, about) or ONLY and run in (joins, needs):
            continue
        begin = time.monotonic()
        try:
            seconds = run(board)
            took = '' if seconds is None else f', {seconds:.1f} s'
            print(f'ok      {about}{took}', flush=True)
        except Exception as e:  # pylint: disable=broad-except
            failed += 1
            print(f'FAILED  {about}: {type(e).__name__}: {e}', flush=True)
            print(f'        after {time.monotonic() - begin:.0f} s, {in_front()} is in front, Moonlight said {heard()}',
                  flush=True)
            shell('input keyevent WAKEUP')
            shell('screencap -p >/sdcard/failed.png')
            adb('pull', '/sdcard/failed.png', f'{WORK}/failed-{failed}.png')
    print(f'{failed} failed' if failed else 'all of them passed')
    sys.exit(1 if failed else 0)


if __name__ == '__main__':
    main()
