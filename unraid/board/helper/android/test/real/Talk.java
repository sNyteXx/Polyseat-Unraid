package polyseat.helper;

import java.io.BufferedReader;
import java.io.InputStreamReader;

/**
 * The app's own talk with a board, without Android. It is given the link that the page opens, or an
 * address and a key, and says what it would do, one thing in a line. The board's service test runs
 * it against the real board.
 */
public final class Talk implements Loop.Device {
    private volatile boolean locked;

    public static void main(String[] given) throws Exception {
        String board = given[0];
        String key = given.length > 1 ? given[1] : null;
        if (key == null) {
            Invitation invited = Invitation.link(given[0]);
            board = invited.board;
            var joined = new Board(board, null).join(invited.code);
            key = (String) joined.get("key");
            say("joined", joined.get("name"), key);
        }
        Talk device = new Talk();
        Loop loop = new Loop(device, new Board(board, key), 1, Loop.HOLD);
        Thread talk = new Thread(loop);
        talk.start();
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in));
        for (String line = in.readLine(); line != null; line = in.readLine()) {
            if (line.equals("network")) loop.network();
            else device.locked = line.equals("lock");
        }
        loop.stop();
        talk.join();
    }

    private static synchronized void say(Object... words) {
        StringBuilder line = new StringBuilder();
        for (Object word : words) line.append(line.length() == 0 ? "" : "\t").append(word);
        System.out.println(line);
    }

    @Override
    public long now() {
        return System.nanoTime() / 1000000;
    }

    @Override
    public boolean online() {
        return true;
    }

    @Override
    public String hello() {
        return "{\"v\":1,\"kind\":\"android\",\"model\":\"Tab\",\"system\":\"Android 16\","
                + "\"moonlight\":[\"com.limelight 12.1\"],\"missing\":[]}";
    }

    @Override
    public boolean carryOut(Order order) {
        if (order.opens) say("open", order.uuid, order.appId, order.app);
        else say("leave");
        return locked;
    }

    @Override
    public void stayAwake(long time) { }

    @Override
    public void wakeAt(long time) { }

    @Override
    public void tell(String trouble, String detail) {
        say("tell", trouble);
    }

    @Override
    public void note(String line) { }

    @Override
    public void revoked() {
        say("revoked");
    }
}
