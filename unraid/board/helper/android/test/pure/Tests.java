package polyseat.helper;

import java.io.File;
import java.io.IOException;
import java.net.UnknownHostException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.time.Instant;
import java.time.ZoneOffset;
import java.time.format.DateTimeFormatter;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;

/** Tests everything that does not need Android. test.sh compiles and runs it. */
public final class Tests {
    interface Test {
        void run() throws Exception;
    }

    private static final String KEY = "0123456789abcdefghijABCDEFGHIJ-_0123456789a";
    private static final String UUID = "2B6A1C0E-0000-4000-8000-0123456789ab";
    private static final String OPEN = "{\"id\":\"7\",\"cmd\":\"open\",\"host\":\"192.0.2.10\","
            + "\"app\":\"Desktop\",\"uuid\":\"" + UUID + "\",\"app_id\":881448767}";
    private static final String LEAVE = "{\"id\":\"8\",\"cmd\":\"leave\"}";
    private static final String GIBBERISH = "Die Antwort des Boards ist nicht zu verstehen";

    private static String only = "";
    private static int run;
    private static int failed;

    private static void test(String name, Test test) {
        if (!name.contains(only)) return;
        run++;
        try {
            test.run();
        } catch (Throwable e) {
            failed++;
            System.out.println("FAILED: " + name);
            e.printStackTrace(System.out);
        }
    }

    static void is(Object wanted, Object got) {
        if (wanted == null ? got != null : !wanted.equals(got)) {
            throw new AssertionError("\n  wanted: " + wanted + "\n  got:    " + got);
        }
    }

    /** The sentence that this ends with. */
    private static String problem(Test test) throws Exception {
        try {
            test.run();
        } catch (Problem e) {
            return e.getMessage();
        }
        throw new AssertionError("there was no problem");
    }

    private static File folder() throws IOException {
        return Files.createTempDirectory(new File(System.getProperty("folder")).toPath(), "test").toFile();
    }

    // ------------------------------------------------------- Links

    private static String link(String link) throws Problem {
        Invitation read = Invitation.link(link);
        return read.board + " " + read.code;
    }

    private static String typed(String address, String code) throws Problem {
        Invitation read = Invitation.typed(address, code);
        return read.board + " " + read.code;
    }

    private static void links() {
        test("a link names the board and the code", () -> {
            is("https://board.example:8443 ABCD2345",
                    link("polyseat://join?board=https%3A%2F%2Fboard.example%3A8443&code=ABCD2345"));
            is("https://board.example ABCD2345",
                    link("polyseat://join/?code=abcd-2345&board=https://Board.Example&more=x"));
        });
        test("a link that is not a whole one is refused", () -> {
            String broken = "Dieser Link ist nicht vollständig. Das Board zeigt ihn noch einmal";
            for (String link : new String[] {
                    "", "polyseat://join", "polyseat://join?", "polyseat://join?code=ABCD2345",
                    "polyseat://join?board=https://board.example",
                    "polyseat://leave?board=https://board.example&code=ABCD2345",
                    "https://join?board=https://board.example&code=ABCD2345",
                    "polyseat://join?board=%zz&code=ABCD2345",
                    // With two of them the question on the screen could show the wrong one.
                    "polyseat://join?board=https://a.example&board=https://b.example&code=ABCD2345",
                    "polyseat://join?board=https://board.example&code=ABCD2345&code=ABCD2346",
                    "polyseat://join?code=ABCD2345&board=https://" + String.join("", Collections.nCopies(999, "a"))}) {
                is(broken, problem(() -> link(link)));
            }
        });
        test("only a plain https address is one", () -> {
            for (String board : new String[] {
                    "http://board.example", "https://", "https://board.example/", "board.example",
                    "https://board.example:0", "https://board.example:65536", "https://board.example:",
                    "https://board.example:123456", "https://good.example@evil.example",
                    "https://board.example%3Fx", "https://board.example%23x", "https://-board.example",
                    "https://board.example%00", "https://b%C3%B6rd.example", "https://board.example%0A",
                    "https://[2001:db8::1]", "javascript:alert(1)", "https://https://board.example"}) {
                is("Das ist keine Adresse eines Boards",
                        problem(() -> link("polyseat://join?code=ABCD2345&board=" + board)));
            }
        });
        test("an address can be typed the way people do", () -> {
            is("https://board.example:8443 ABCD2345", typed("board.example:8443", "abcd 2345"));
            is("https://board.example:8443 ABCD2345", typed(" https://board.example:8443/ ", "ABCD-2345"));
            is("https://board.example ABCD2345", typed("https://BOARD.example/helper/android?x=1", "ABCD2345"));
            is("board.example:8443", Invitation.shown("https://board.example:8443"));
            is("Die Adresse muss mit https:// anfangen",
                    problem(() -> typed("http://board.example", "ABCD2345")));
            is("Das ist keine Adresse eines Boards", problem(() -> typed("", "ABCD2345")));
        });
        test("a code has eight letters or digits", () -> {
            for (String code : new String[] {"", "ABCD234", "ABCD23456", "ABCD234!", "ÄBCD2345", "ABCD_2345"}) {
                is("Der Code hat acht Buchstaben oder Ziffern",
                        problem(() -> typed("board.example", code)));
            }
        });
    }

    // ------------------------------------------------------- Orders

    private static void refused(String problem, String change, String into) throws Problem {
        if (!OPEN.contains(change)) throw new AssertionError("nothing to change: " + change);
        is(problem, Order.read(OPEN.replace(change, into)).problem);
    }

    private static void orders() {
        test("an order is read as it was sent", () -> {
            Order open = Order.read(OPEN);
            is(null, open.problem);
            is("7", open.id);
            is(true, open.opens);
            // The case matters to Moonlight.
            is(UUID, open.uuid);
            is("Desktop", open.app);
            is(881448767, open.appId);
            Order leave = Order.read(LEAVE);
            is(null, leave.problem);
            is("8", leave.id);
            is(false, leave.opens);
        });
        test("what is new in an order does no harm", () ->
                is(null, Order.read(OPEN.replace("{", "{\"new\":{\"a\":[1,2.5,null,true]},")).problem));
        test("an unknown order is answered with an error", () ->
                is("Diesen Auftrag kennt der Helfer nicht. Er sollte neu installiert werden",
                        Order.read("{\"id\":\"9\",\"cmd\":\"reboot\"}").problem));
        test("a host is an id with all of its parts", () -> {
            for (String uuid : new String[] {
                    "", "2B6A1C0E", UUID + "0", UUID.replace("-", ""), UUID.replace('A', 'G'),
                    UUID.replace("-", " "), UUID + "\\n", "../" + UUID.substring(3)}) {
                refused("Das ist keine Kennung eines Hosts", UUID, uuid);
            }
            refused("Das ist keine Kennung eines Hosts", "\"" + UUID + "\"", "7");
        });
        test("the number of an app fits what Moonlight makes of it", () -> {
            is(Integer.MAX_VALUE, Order.read(OPEN.replace("881448767", "2147483647")).appId);
            is(null, Order.read(OPEN.replace("881448767", "2147483647")).problem);
            for (String number : new String[] {
                    "2147483648", "-2147483649", "4294967295", "99999999999999999999", "1.5", "1e3",
                    "\"881448767\"", "null", "true"}) {
                refused("Das ist keine Nummer einer App", "881448767", number);
            }
            refused("Das ist keine Nummer einer App", ",\"app_id\":881448767", "");
        });
        test("the name of an app may be anything that can be read", () -> {
            for (String name : new String[] {
                    "Baldur's Gate 3", "--es UUID \\\"x\\\"", "Ein schöner Tag; rm -rf /", "$(id)", "日本"}) {
                is(null, Order.read(OPEN.replace("Desktop", name)).problem);
            }
            for (String name : new String[] {
                    "", "Desk\\ntop", "Desk\\u0000top", "Desk\\u009btop",
                    String.join("", Collections.nCopies(201, "a"))}) {
                refused("Das ist kein Name einer App", "Desktop", name);
            }
        });
        test("an order without a proper id cannot even be answered", () -> {
            for (String id : new String[] {
                    "", "a b", "ä", "7\\n", "..", String.join("", Collections.nCopies(65, "7"))}) {
                is(GIBBERISH, problem(() -> Order.read(OPEN.replace("\"7\"", "\"" + id + "\""))));
            }
            is(GIBBERISH, problem(() -> Order.read("{\"cmd\":\"leave\"}")));
        });
    }

    // ------------------------------------------------------- Answers

    private static void answers() {
        test("what is not one whole object is refused", () -> {
            for (String text : new String[] {
                    "", " ", "null", "7", "\"a\"", "[]", "{", "}", "{\"a\"}", "{\"a\":}", "{\"a\":1,}",
                    "{,}", "{a:1}", "{'a':1}", "{\"a\":1}x", "{\"a\":1}{}", "{\"a\":01}", "{\"a\":+1}",
                    "{\"a\":.5}", "{\"a\":1.}", "{\"a\":NaN}", "{\"a\":tru}", "{\"a\":\"b}",
                    "{\"a\":\"\\x\"}", "{\"a\":\"\\u12\"}", "{\"a\":\"\\u12g4\"}", "{\"a\":\"\\", "{\"a\":\"\n\"}",
                    "{\"a\":1 \"b\":2}", "{\"a\":[1,]}", "{\"a\":[1 2]}", "{\"a\":-}", "<html></html>",
                    // Whoever checks it and whoever uses it could take another one of the two.
                    "{\"id\":\"7\",\"id\":\"8\"}",
                    "{\"a\":" + String.join("", Collections.nCopies(100000, "[")) }) {
                is(GIBBERISH, problem(() -> Json.read(text)));
            }
        });
        test("what is read is what was written", () -> {
            Map<String, Object> all = new LinkedHashMap<>();
            all.put("text", "Ä \"quoted\" \\ back\nslash \u0001 \uD83C\uDFAE");
            all.put("number", -42L);
            all.put("half", 0.5);
            all.put("yes", true);
            all.put("nothing", null);
            all.put("list", Arrays.asList("a", 1L, new LinkedHashMap<>(), new ArrayList<>()));
            is(all, Json.read(Json.write(all)));
            is(all, Json.read(" \t\r\n" + Json.write(all).replace(",", " ,\n") + " "));
            is("{a=/\b\f\n\r\tä}", Json.read("{\"a\":\"\\/\\b\\f\\n\\r\\t\\u00e4\"}").toString());
        });
    }

    // ------------------------------------------------------- What is missing

    private static Map<String, String> installed(String... names) {
        Map<String, String> installed = new LinkedHashMap<>();
        for (String name : names) installed.put(name, name.endsWith("noir") ? "20.2.6" : "12.1");
        return installed;
    }

    private static void conditions() {
        String moonlight = "com.limelight";
        String artemis = "com.limelight.noir";
        test("the board gets to know what there is and what is missing", () -> {
            is("{\"v\":1,\"kind\":\"android\",\"model\":\"SM-X910\",\"system\":\"15\","
                    + "\"moonlight\":[\"com.limelight 12.1\"],\"missing\":[\"overlay\"]}",
                    new Condition(installed(moonlight), null, false, true, true).hello(1, "SM-X910", "15"));
            Condition nothing = new Condition(installed(), moonlight, false, false, false);
            is("[moonlight, overlay, battery, notify]", nothing.missing().toString());
            is(null, nothing.used());
            Condition all = new Condition(installed(artemis), null, true, true, true);
            is("[]", all.missing().toString());
            is(artemis, all.used());
        });
        test("the Moonlight that was chosen comes first", () -> {
            Map<String, String> both = installed(artemis, moonlight);
            is("[com.limelight, com.limelight.noir]",
                    new Condition(both, null, true, true, true).moonlight.keySet().toString());
            is("[com.limelight.noir, com.limelight]",
                    new Condition(both, artemis, true, true, true).moonlight.keySet().toString());
            // It was removed in the meantime.
            is(moonlight, new Condition(installed(moonlight), artemis, true, true, true).used());
        });
    }

    // ------------------------------------------------------- Files

    private static void files() {
        test("the log begins anew when it is full", () -> {
            File folder = folder();
            Journal journal = new Journal(folder);
            is("[]", journal.last(3).toString());
            journal.add("eins\n zwei\t drei");
            is("eins zwei drei", journal.last(3).get(0).substring(20));
            for (int i = 0; i < 1100; i++) journal.add(String.join("", Collections.nCopies(80, "x")) + i);
            File old = new File(folder, "helper.log.old");
            is(true, old.length() > 100 * 1024 && old.length() < 101 * 1024);
            is(true, new File(folder, "helper.log").length() < 20 * 1024);
            is("[1099, 1098]", Arrays.asList(
                    journal.last(2).get(0).substring(100), journal.last(2).get(1).substring(100)).toString());
        });
        test("what was agreed on outlasts a restart", () -> {
            File folder = folder();
            Store store = new Store(folder);
            is(null, store.key());
            store.choose("com.limelight.noir");
            store.join("https://board.example", KEY, "Tablet");
            store = new Store(folder);
            is("https://board.example " + KEY + " Tablet com.limelight.noir",
                    store.board() + " " + store.key() + " " + store.name() + " " + store.moonlight());
            // The board has just given it a new key, and only then says that the old one is gone.
            store.revoke(KEY.replace('0', '1'));
            is(KEY, new Store(folder).key());
            store.revoke(KEY);
            store = new Store(folder);
            // The page can still say which board it was.
            is("https://board.example null", store.board() + " " + store.key());
            store.leave();
            store = new Store(folder);
            is("null null null com.limelight.noir",
                    store.board() + " " + store.key() + " " + store.name() + " " + store.moonlight());
            is(1, folder.list().length);
        });
        test("a damaged file is like none", () -> {
            File folder = folder();
            Files.write(new File(folder, "helper.json").toPath(), "{\"key\":\"abc".getBytes(StandardCharsets.UTF_8));
            is(null, new Store(folder).key());
        });
    }

    // ------------------------------------------------------- Requests

    /** Asks in a thread of its own, so that the test can play the board. Returns how it ended. */
    private static BlockingQueue<Object> ask(Ask ask) {
        BlockingQueue<Object> end = new LinkedBlockingQueue<>();
        new Thread(() -> {
            try {
                end.add(ask.run());
            } catch (Throwable e) {
                end.add(e);
            }
        }).start();
        return end;
    }

    interface Ask {
        Object run() throws Exception;
    }

    private static String said(BlockingQueue<Object> end) throws InterruptedException {
        Object said = Server.soon(end, "end of the request");
        if (said instanceof Problem) return ((Problem) said).getMessage();
        if (said instanceof IOException) return Board.why((IOException) said);
        return said.toString();
    }

    private static void requests() {
        test("a code turns into a key", () -> {
            Server server = new Server();
            Board board = new Board(server.address(), null);
            BlockingQueue<Object> end = ask(() -> board.join("ABCD2345"));
            Server.Request join = server.question();
            is(true, join.head.startsWith("POST /api/helper/join HTTP/1.1\r\n"));
            is(false, join.head.contains("Authorization"));
            is(true, join.head.contains("Connection: close\r\n"));
            is("{\"code\":\"ABCD2345\"}", join.body);
            join.answer(200, "{\"key\":\"" + KEY + "\",\"name\":\" Mein\\nTablet \",\"more\":1}");
            is("{key=" + KEY + ", name=Mein Tablet, more=1}", said(end));
        });
        test("the board can refuse a code in its own words", () -> {
            Server server = new Server();
            Board board = new Board(server.address(), null);
            String[][] cases = {
                {"403", "{\"error\":\"Der Code ist abgelaufen\"}", "Der Code ist abgelaufen"},
                {"403", "{}", "Der Code gilt nicht"},
                {"403", "<html>", GIBBERISH},
                {"200", "{\"key\":\"short\",\"name\":\"Tablet\"}", GIBBERISH},
                {"200", "{\"name\":\"Tablet\"}", GIBBERISH},
                {"302", "", "Das Board schickt den Helfer woanders hin"},
                {"404", "{\"error\":\"x\"}", "Das Board antwortet anders als erwartet (404)"},
                {"200", String.join("", Collections.nCopies(66000, " ")), "Die Antwort des Boards ist zu lang"},
            };
            for (String[] one : cases) {
                BlockingQueue<Object> end = ask(() -> board.join("ABCD2345"));
                server.question().answer(Integer.parseInt(one[0]), one[1], "Location: https://evil.example/");
                is(one[2], said(end));
            }
        });
        test("a certificate for another name is none", () -> {
            Server server = new Server();
            String address = server.address().replace("localhost", "127.0.0.1");
            is("Das Zertifikat des Boards gilt nicht", said(ask(() -> new Board(address, KEY).hello("{}"))));
        });
        test("trouble has a name that people understand", () -> {
            Server server = new Server();
            server.socket.close();
            is("Das Board antwortet nicht", said(ask(() -> new Board(server.address(), KEY).hello("{}"))));
            is("Die Adresse des Boards ist in diesem Netz nicht bekannt",
                    Board.why(new IOException(new UnknownHostException("board.example"))));
            is("Das Board antwortet nicht", Board.why(null));
        });
    }

    // ------------------------------------------------------- The loop

    /** A device that is made up. It sleeps when the test says so. */
    private static final class Fake implements Loop.Device {
        final BlockingQueue<String> events = new LinkedBlockingQueue<>();
        final List<Long> locks = Collections.synchronizedList(new ArrayList<>());
        volatile long slept;
        volatile long alarm;
        volatile boolean online = true;
        volatile String hello = "{\"v\":1}";
        volatile String result = "ok";
        /** Happens as soon as it is connected. */
        volatile Runnable meanwhile = () -> { };

        public long now() {
            return System.nanoTime() / 1000000 + slept;
        }

        public boolean online() {
            return online;
        }

        public String hello() {
            return hello;
        }

        public boolean carryOut(Order order) throws Problem {
            events.add((order.opens ? "open " : "leave ") + order.id);
            if (result.equals("crash")) throw new SecurityException("no");
            if (!result.equals("ok") && !result.equals("locked")) throw new Problem(result);
            return result.equals("locked");
        }

        public void stayAwake(long time) {
            locks.add(time);
        }

        public void wakeAt(long time) {
            alarm = time;
        }

        public void tell(String trouble, String detail) {
            events.add(trouble == null ? "connected" : trouble);
            if (trouble == null) meanwhile.run();
        }

        public void note(String line) {
            events.add("note " + line);
        }

        public void revoked() {
            events.add("revoked");
        }

        String event() throws InterruptedException {
            return Server.soon(events, "event");
        }
    }

    /** A loop between the two that are made up. */
    private static final class Scene implements AutoCloseable {
        final Server server = new Server();
        final Fake device = new Fake();
        final Loop loop = new Loop(device, new Board(server.address(), KEY), 1, Loop.HOLD);
        final Thread thread = new Thread(loop, "loop");

        Scene() throws IOException {
        }

        /** Up to the point where the question is open. */
        Server.Request begin() throws Exception {
            thread.start();
            is("{\"v\":1}", server.said("hello").body);
            is("connected", device.event());
            return server.question();
        }

        String done() throws InterruptedException {
            return server.said("done").body;
        }

        /** Falls asleep until the alarm that was set. Returns for how many seconds. */
        long sleep() throws InterruptedException {
            // The loop has gone to rest when it lets go of the device.
            for (int i = 0; thread.getState() != Thread.State.TIMED_WAITING; i++) {
                if (i > 1000) throw new AssertionError("does not rest");
                Thread.sleep(5);
            }
            long time = device.alarm - device.now();
            device.slept += time;
            loop.alarm();
            return Math.round(time / 1000.0);
        }

        @Override
        public void close() throws Exception {
            loop.stop();
            thread.join(5000);
            if (thread.isAlive()) throw new AssertionError("does not stop");
        }
    }

    private static String date(long time) {
        return "Date: " + DateTimeFormatter.RFC_1123_DATE_TIME.format(
                Instant.ofEpochMilli(time).atOffset(ZoneOffset.UTC));
    }

    private static void loops() {
        test("an order is carried out and answered", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                is("v=1&wait=540", question.query);
                is(true, question.head.contains("Authorization: Bearer " + KEY + "\r\n"));
                question.answer(200, OPEN);
                is("{\"id\":\"7\",\"ok\":true}", s.done());
                is("open 7", s.device.event());
                is("note Öffnen von Desktop: ok", s.device.event());
                question = s.server.question();
                s.device.result = "locked";
                question.answer(200, OPEN);
                is("{\"id\":\"7\",\"ok\":true,\"locked\":true}", s.done());
                s.server.question().answer(200, LEAVE);
                is("open 7", s.device.event());
                is("note Öffnen von Desktop: gesperrt", s.device.event());
                is("leave 8", s.device.event());
                s.done();
                // It has introduced itself once, and that is enough.
                s.server.question();
                is(0, s.server.said.size());
            }
        });
        test("what goes wrong is told in a sentence", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                s.device.result = "Moonlight ist weg";
                question.answer(200, OPEN);
                is("{\"id\":\"7\",\"ok\":false,\"error\":\"Moonlight ist weg\"}", s.done());
                s.device.result = "crash";
                s.server.question().answer(200, OPEN);
                is("{\"id\":\"7\",\"ok\":false,\"error\":\"Android lässt das nicht zu (SecurityException)\"}",
                        s.done());
                s.device.events.clear();
                s.server.question().answer(200, "{\"id\":\"9\",\"cmd\":\"reboot\"}");
                is("{\"id\":\"9\",\"ok\":false,\"error\":"
                        + "\"Diesen Auftrag kennt der Helfer nicht. Er sollte neu installiert werden\"}", s.done());
                // Refused before anything has happened on the device.
                is("note Auftrag 9: Diesen Auftrag kennt der Helfer nicht. Er sollte neu installiert werden",
                        s.device.event());
            }
        });
        test("an answer that gets lost is not sent twice", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                s.server.status.put("done", 500);
                question.answer(200, LEAVE);
                s.done();
                is("leave 8", s.device.event());
                is("note Verlassen: ok", s.device.event());
                is("note Die Antwort kam nicht an: Das Board antwortet anders als erwartet (500)", s.device.event());
                s.server.said("hello");
                s.server.question();
                is(0, s.server.said.size());
            }
        });
        test("nothing to do is asked again at once, unless the board does not hold it", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                s.device.slept += 540 * Loop.SECOND;
                question.answer(204, "");
                question = s.server.question();
                for (long pause : new long[] {2, 4, 8}) {
                    question.answer(204, "");
                    is(pause, s.sleep());
                    question = s.server.question();
                }
                s.device.slept += 540 * Loop.SECOND;
                question.answer(204, "");
                s.server.question().answer(204, "");
                is(2L, s.sleep());
            }
        });
        test("the pauses grow up to five minutes", () -> {
            List<Long> pauses = new ArrayList<>();
            for (int failed = 1; failed < 12; failed++) pauses.add(Loop.pause(failed) / Loop.SECOND);
            is("[2, 4, 8, 16, 32, 64, 128, 256, 300, 300, 300]", pauses.toString());
            is(300 * Loop.SECOND, Loop.pause(Integer.MAX_VALUE));
        });
        test("a board that has gone is looked for until it is back", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                s.server.status.put("hello", 503);
                question.answer(503, "");
                is("Das Board antwortet anders als erwartet (503)", s.device.event());
                for (long pause : new long[] {2, 4, 8}) {
                    is(pause, s.sleep());
                    s.server.said("hello");
                }
                s.server.status.clear();
                is(16L, s.sleep());
                s.server.said("hello");
                s.server.question();
                // It has not said so once per try.
                is("connected", s.device.event());
                is(0, s.device.events.size());
            }
        });
        test("another network is a reason to ask anew", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                s.loop.network();
                question.gone();
                s.server.said("hello");
                question = s.server.question();
                // Without a network nothing is tried, and with it at once.
                s.device.online = false;
                s.loop.network();
                question.gone();
                is("Dieses Gerät hat kein Netz", s.device.event());
                is(3600L, s.sleep());
                is(0, s.server.said.size());
                s.device.online = true;
                s.loop.network();
                s.server.said("hello");
                s.server.question();
                is("connected", s.device.event());
            }
        });
        test("a question that nobody has answered is asked anew", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                // Too early: this belongs to a pause that is long over.
                s.loop.alarm();
                Thread.sleep(200);
                is(0, s.server.questions.size());
                is(600L, Math.round((s.device.alarm - s.device.now()) / 1000.0));
                s.device.slept += 600 * Loop.SECOND;
                s.loop.alarm();
                question.gone();
                s.server.said("hello");
                s.server.question();
            }
        });
        test("somebody at the device is a reason to look", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                s.loop.look();
                Thread.sleep(200);
                is(0, s.server.questions.size());
                // Something is missing that was there.
                s.device.hello = "{\"v\":1,\"missing\":[\"overlay\"]}";
                s.loop.look();
                question.gone();
                is(s.device.hello, s.server.said("hello").body);
                question = s.server.question();
                // The last contact is an old one.
                s.device.slept += 61 * Loop.SECOND;
                s.loop.look();
                question.gone();
                s.server.said("hello");
                s.server.question();
                is(0, s.device.events.size());
            }
        });
        test("what changes while it introduces itself is not lost", () -> {
            try (Scene s = new Scene()) {
                String news = "{\"v\":1,\"missing\":[]}";
                s.device.meanwhile = () -> {
                    s.device.hello = news;
                    s.loop.look();
                };
                s.thread.start();
                is("{\"v\":1}", s.server.said("hello").body);
                is(news, s.server.said("hello").body);
                s.server.question();
            }
        });
        test("the device may sleep as soon as the question has left it", () -> {
            try (Scene s = new Scene()) {
                Server.Request question = s.begin();
                Thread.sleep(200);
                is("[15000, 1000]", s.device.locks.toString());
                s.device.locks.clear();
                question.answer(200, LEAVE);
                s.done();
                s.server.question().answer(503, "");
                for (int i = 0; s.device.locks.size() < 4 && i < 1000; i++) Thread.sleep(5);
                is("[60000, 15000, 1000, 0]", s.device.locks.toString());
            }
        });
        test("an order that took too long is not carried out", () -> {
            try (Scene s = new Scene()) {
                long board = 1700000000000L;
                s.server.headers = new String[] {date(board)};
                Server.Request question = s.begin();
                // Fetched after 8 s, and that is still in time.
                s.device.slept += 100 * Loop.SECOND;
                question.answer(200, LEAVE, date(board + 92 * Loop.SECOND));
                is("{\"id\":\"8\",\"ok\":true}", s.done());
                is("leave 8", s.device.event());
                is("note Verlassen: ok", s.device.event());
                // This one lay around for 30 s, because the device was asleep.
                question = s.server.question();
                s.device.slept += 100 * Loop.SECOND;
                question.answer(200, OPEN, date(board + 170 * Loop.SECOND));
                is("{\"id\":\"7\",\"ok\":false,\"error\":\"Der Auftrag kam zu spät auf dem Gerät an\"}", s.done());
                is("note Öffnen von Desktop: Der Auftrag kam zu spät auf dem Gerät an", s.device.event());
                // It may also be that a clock was changed, so they are compared again.
                s.server.said("hello");
                s.server.question().answer(200, LEAVE, date(board));
                is("{\"id\":\"8\",\"ok\":true}", s.done());
            }
        });
        test("an order is not taken for a late one because two clocks have drifted apart", () -> {
            try (Scene s = new Scene()) {
                long board = 1700000000000L;
                s.server.headers = new String[] {date(board)};
                Server.Request question = s.begin();
                // Two hours, in which the clock of the device gains 21 s. A real one takes days for that.
                for (int i = 1; i <= 14; i++) {
                    s.device.slept += 540 * Loop.SECOND + 1500;
                    s.server.headers = new String[] {date(board + i * 540 * Loop.SECOND)};
                    question.answer(204, "", s.server.headers);
                    question = s.server.question();
                }
                question.answer(200, LEAVE, s.server.headers);
                is("leave 8", s.device.event());
                is("hello", s.server.said("hello").what);
                is("hello", s.server.said("hello").what);
                is("done", s.server.said("done").what);
            }
        });
        test("without a date an order is late when the board must have answered before", () -> {
            is(false, Loop.isLate(0, 559 * Loop.SECOND, 540, 0, null));
            is(true, Loop.isLate(0, 561 * Loop.SECOND, 540, 0, null));
            is(true, Loop.isLate(0, 561 * Loop.SECOND, 540, 1700000000000L, null));
            // A clock that was set back tells nothing, and that is no reason to refuse.
            is(false, Loop.isLate(0, Loop.SECOND, 540, 1700000000000L, 1600000000000L));
        });
        for (String where : new String[] {"hello", "next", "done"}) {
            test("a key that is worth nothing ends it, seen at " + where, () -> {
                try (Scene s = new Scene()) {
                    if (where.equals("hello")) {
                        s.server.status.put("hello", 401);
                        s.thread.start();
                    } else {
                        Server.Request question = s.begin();
                        s.server.status.put("done", 401);
                        if (where.equals("next")) question.answer(401, "{\"error\":\"x\"}");
                        else question.answer(200, LEAVE);
                    }
                    s.thread.join(5000);
                    is(false, s.thread.isAlive());
                    String last = "";
                    while (!s.device.events.isEmpty()) last = s.device.event();
                    is("revoked", last);
                    is(0, s.server.questions.size());
                }
            });
        }
        test("an answer that makes no sense is no reason to hurry", () -> {
            try (Scene s = new Scene()) {
                s.begin().answer(200, "<html>");
                is(GIBBERISH, s.device.event());
                is(2L, s.sleep());
                s.server.said("hello");
                s.server.question();
            }
        });
        test("it can be stopped at any time", () -> {
            // Also while it is dialling, when there is no connection yet that could be cut.
            for (int i = 0; i < 40; i++) {
                Scene s = new Scene();
                s.thread.start();
                Thread.sleep(i);
                s.close();
            }
        });
        test("it stops while it waits, and while it rests", () -> {
            Scene waiting = new Scene();
            Server.Request question = waiting.begin();
            waiting.close();
            question.gone();
            Scene resting = new Scene();
            resting.begin().answer(503, "");
            resting.device.event();
            resting.close();
        });
    }

    public static void main(String[] args) {
        if (args.length > 0) only = args[0];
        links();
        orders();
        answers();
        conditions();
        files();
        requests();
        loops();
        if (run == 0) System.out.println("no test has that in its name");
        System.out.println((run - failed) + " of " + run + " tests passed");
        // Not everything that was started has an end.
        System.exit(failed > 0 || run == 0 ? 1 : 0);
    }
}
