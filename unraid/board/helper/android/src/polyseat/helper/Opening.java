package polyseat.helper;

/**
 * An order to show a stream on its way through the app: from the service, which has it, to the page
 * that gets past the keyguard, and back.
 */
final class Opening {
    private static Opening latest;

    private enum State { NEW, LOCKED, DONE, FAILED }

    final Order order;
    /** The package to open it with. */
    final String moonlight;
    /** Somebody was using the device, so there may be a stream that has to end first. */
    final boolean inUse;
    /** When to give up, on the clock that goes on while the device sleeps. */
    final long end;

    private State state = State.NEW;
    private String problem;

    private Opening(Order order, String moonlight, boolean inUse, long end) {
        this.order = order;
        this.moonlight = moonlight;
        this.inUse = inUse;
        this.end = end;
    }

    /** Takes the place of an earlier one that still waits for somebody to unlock the device. */
    static synchronized Opening begin(Order order, String moonlight, boolean inUse, long end) {
        cancel();
        latest = new Opening(order, moonlight, inUse, end);
        return latest;
    }

    /** What the page has to do. Null if there is nothing. */
    static synchronized Opening latest() {
        return latest != null && latest.isOpen() ? latest : null;
    }

    static synchronized void cancel() {
        if (latest != null) latest.failed("Der Auftrag wurde abgebrochen");
    }

    synchronized boolean isOpen() {
        return state == State.NEW || state == State.LOCKED;
    }

    void locked() {
        become(State.LOCKED, null);
    }

    void done() {
        become(State.DONE, null);
    }

    void failed(String problem) {
        become(State.FAILED, problem);
    }

    private synchronized void become(State next, String why) {
        if (!isOpen()) return;
        state = next;
        problem = why;
        notifyAll();
    }

    /** Waits until the page has something to say. Tells whether it has. */
    synchronized boolean await(long time) {
        long end = System.nanoTime() / 1000000 + time;
        try {
            for (long left = time; state == State.NEW && left > 0;
                    left = end - System.nanoTime() / 1000000) {
                wait(left);
            }
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        return state != State.NEW;
    }

    /** Tells whether it waits for somebody to unlock the device. */
    synchronized boolean result() throws Problem {
        if (state == State.FAILED) throw new Problem(problem);
        return state == State.LOCKED;
    }
}
