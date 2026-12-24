package polyseat.helper;

import java.io.IOException;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * Keeps one question open at the board, and has done what it answers, until it is told to stop or
 * the key is worth nothing any more. It knows nothing of Android, so the tests can run all of it.
 */
final class Loop implements Runnable {
    static final long SECOND = 1000;
    /**
     * For how many seconds the board may hold a question. While a device sleeps, Android lets an
     * app set off an alarm every nine minutes, so a longer one could not be looked after.
     */
    static final int HOLD = 540;

    /** What it needs from the device it runs on. */
    interface Device {
        /** Milliseconds, on a clock that goes on while the device sleeps. */
        long now();

        boolean online();

        /** What the board should know about this device. */
        String hello();

        /** Tells whether it now waits for somebody to unlock the device. */
        boolean carryOut(Order order) throws Problem;

        /** Keeps the device awake for this long, whatever was said before. */
        void stayAwake(long time);

        /** Calls {@link #alarm} at this time or some minutes later, even if the device sleeps by then. */
        void wakeAt(long time);

        /** How the connection is: good if there is no trouble. The detail is for the log. */
        void tell(String trouble, String detail);

        void note(String line);

        /** The key is worth nothing any more, and nothing is asked with it again. */
        void revoked();
    }

    private final Device device;
    private final Board board;
    private final int version;
    private final int hold;

    // Only the loop itself uses these.
    /** By how much the clock of the board is ahead of ours. Null if the board does not say. */
    private Long ahead;
    /** When the two were compared. */
    private long compared;
    /** The trouble that was told last. Empty if nothing was told yet. */
    private String told = "";

    // These are for everybody who holds the lock.
    private boolean stopped;
    /** Something has happened that ends a pause and makes an open question a doubtful one. */
    private boolean stirred;
    private boolean resting;
    private int failed;
    /** What the board knows about this device. Null if it has to be told again. */
    private String known;
    /** When the board was last heard of. */
    private long heard;
    /** By when whatever is going on should be over. */
    private long due;

    Loop(Device device, Board board, int version, int hold) {
        this.device = device;
        this.board = board;
        this.version = version;
        this.hold = hold;
    }

    // ------------------------------------------------------- What happens around it

    synchronized void stop() {
        stopped = true;
        board.close();
        notifyAll();
    }

    /** The network is there again, or it is another one. */
    synchronized void network() {
        failed = 0;
        stir();
    }

    /** What {@link Device#wakeAt} has asked for. */
    synchronized void alarm() {
        // A device that sleeps does not notice that its time is up, nor that the board has gone.
        if (device.now() >= due) stir();
    }

    /** Somebody is at the device, and may have changed what the board should know. */
    synchronized void look() {
        if (resting || device.now() - heard > 60 * SECOND || !device.hello().equals(known)) stir();
    }

    private void stir() {
        stirred = true;
        device.stayAwake(15 * SECOND);
        board.hangUp();
        notifyAll();
    }

    // ------------------------------------------------------- The loop

    @Override
    public void run() {
        long pause = 0;
        while (rest(pause)) {
            if (!device.online()) {
                tell("Dieses Gerät hat kein Netz", null);
                // As a rule network() ends this.
                pause = 3600 * SECOND;
                continue;
            }
            device.stayAwake(15 * SECOND);
            try {
                greet();
                pause = ask();
            } catch (Board.Revoked e) {
                device.revoked();
                return;
            } catch (Problem e) {
                pause = missed(e.getMessage(), null);
            } catch (IOException e) {
                pause = missed(Board.why(e), e.toString());
            } catch (RuntimeException e) {
                // Android has a few of its own for a network that it does not let us use.
                pause = missed(Board.why(null), e.toString());
            }
        }
    }

    /** Waits, unless something happens that is worth a try. Tells whether to go on. */
    private synchronized boolean rest(long pause) {
        if (pause > 0) {
            expect(pause);
            device.stayAwake(0);
        }
        resting = true;
        try {
            for (long left = pause; left > 0 && !stirred && !stopped; left = due - device.now()) {
                wait(left);
            }
        } catch (InterruptedException e) {
            stopped = true;
        }
        resting = false;
        stirred = false;
        board.pickUp();
        return !stopped;
    }

    private synchronized void expect(long time) {
        due = device.now() + time;
        device.wakeAt(due);
    }

    private synchronized long missed(String trouble, String detail) {
        known = null;
        // It was us who hung up.
        if (stirred || stopped) return 0;
        tell(trouble, detail);
        return pause(++failed);
    }

    /** Introduces the device, unless the board knows it like this already. */
    private void greet() throws IOException, Problem, Board.Revoked {
        expect(60 * SECOND);
        String hello = device.hello();
        synchronized (this) {
            // No two clocks go equally fast. Over some days that would make every order a late one.
            if (hello.equals(known) && device.now() - compared < 3600 * SECOND) return;
        }
        Board.Answer answer = board.hello(hello);
        compared = device.now();
        ahead = answer.sent == 0 ? null : answer.sent - compared;
        synchronized (this) {
            known = hello;
            heard = compared;
        }
        tell(null, null);
    }

    /** Asks for an order and has it carried out. Returns how long to wait before the next one. */
    private long ask() throws IOException, Problem, Board.Revoked {
        long asked = device.now();
        expect((hold + 60) * SECOND);
        // In a second the question has left the device. The answer wakes it up.
        Board.Answer answer = board.next(version, hold, () -> device.stayAwake(SECOND));
        long now = device.now();
        synchronized (this) {
            heard = now;
            if (stopped) return 0;
            // A board that does not hold the question must not keep this device busy.
            boolean held = now - asked >= Math.min(hold, 10) * SECOND;
            if (answer.status == 204 && !held) return pause(++failed);
        }
        if (answer.status != 204) {
            device.stayAwake(60 * SECOND);
            Order order = Order.read(answer.text);
            work(order, isLate(asked, now, hold, answer.sent, ahead));
        }
        synchronized (this) {
            failed = 0;
        }
        return 0;
    }

    private void work(Order order, boolean late) throws Board.Revoked {
        String problem = order.problem;
        boolean locked = false;
        if (problem == null && late) {
            problem = "Der Auftrag kam zu spät auf dem Gerät an";
            // Unless a clock was changed. Another hello compares them again.
            forget();
        }
        if (problem == null) {
            try {
                locked = device.carryOut(order);
            } catch (Problem e) {
                problem = e.getMessage();
            } catch (RuntimeException e) {
                problem = "Android lässt das nicht zu (" + e.getClass().getSimpleName() + ")";
            }
        }
        device.note(order + ": " + (problem != null ? problem : locked ? "gesperrt" : "ok"));

        Map<String, Object> done = new LinkedHashMap<>();
        done.put("id", order.id);
        done.put("ok", problem == null);
        if (locked) done.put("locked", true);
        if (problem != null) done.put("error", problem);
        try {
            board.done(Json.write(done));
        } catch (Problem | IOException | RuntimeException e) {
            // The board gives up by itself, and a second try would come too late.
            device.note("Die Antwort kam nicht an: " + e.getMessage());
            forget();
        }
    }

    private synchronized void forget() {
        known = null;
    }

    private void tell(String trouble, String detail) {
        if (trouble == null ? told == null : trouble.equals(told)) return;
        told = trouble;
        device.tell(trouble, detail);
    }

    // ------------------------------------------------------- How long is long

    /** Before the next try, after so many that came to nothing: 2 s, 4 s, up to five minutes. */
    static long pause(int failed) {
        return failed > 8 ? 300 * SECOND : SECOND << failed;
    }

    /**
     * Whether an order was on its way for so long that nobody expects it any more. The board waits
     * 20 s for an answer, and some of that is needed to carry it out. If the board does not tell
     * the time, all that is certain is by when it must have answered.
     */
    static boolean isLate(long asked, long now, int hold, long sent, Long ahead) {
        if (sent != 0 && ahead != null) return now + ahead - sent > 15 * SECOND;
        return now - asked > (hold + 20) * SECOND;
    }
}
