package polyseat.helper;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.Proxy;
import java.net.URI;
import java.net.URL;
import java.net.UnknownHostException;
import java.nio.charset.StandardCharsets;
import java.security.cert.CertificateException;
import java.util.Collections;
import java.util.Map;
import javax.net.ssl.SSLPeerUnverifiedException;

/**
 * The board. Its address begins with https and its certificate has to be one that Android trusts
 * by itself, without any exception.
 */
final class Board {
    /** An answer is an order or a sentence. */
    private static final int LIMIT = 64 * 1024;
    /** Seconds until something small is said and answered. */
    private static final int SOON = 10;

    /** The board does not know the key any more. */
    static final class Revoked extends Exception {
        private static final long serialVersionUID = 1;
    }

    static final class Answer {
        final int status;
        final String text;
        /** When it was sent, by the clock of the board. 0 if the board does not say. */
        final long sent;

        Answer(int status, String text, long sent) {
            this.status = status;
            this.text = text;
            this.sent = sent;
        }
    }

    private final String address;
    private final String key;
    private HttpURLConnection waiting;
    private boolean hungUp;
    private boolean closed;

    /** The key may be null for {@link #join}, which is there to get one. */
    Board(String address, String key) {
        this.address = address;
        this.key = key;
    }

    /** Turns a code into a key, and tells what the board calls this device. */
    Map<String, Object> join(String code) throws IOException, Problem, Revoked {
        String body = Json.write(Collections.singletonMap("code", code));
        Answer answer = ask(open("/api/helper/join", SOON), body, null);
        if (answer.status == 403) {
            Object why = Json.read(answer.text).get("error");
            throw new Problem(why instanceof String ? line((String) why) : "Der Code gilt nicht");
        }
        Map<String, Object> joined = Json.read(expect(200, answer).text);
        Object fresh = joined.get("key");
        if (!(fresh instanceof String) || !((String) fresh).matches("[A-Za-z0-9_-]{43}")) {
            throw new Problem("Die Antwort des Boards ist nicht zu verstehen");
        }
        Object name = joined.get("name");
        joined.put("name", name instanceof String ? line((String) name) : "");
        return joined;
    }

    Answer hello(String hello) throws IOException, Problem, Revoked {
        return expect(204, ask(open("/api/helper/hello", SOON), hello, null));
    }

    void done(String done) throws IOException, Problem, Revoked {
        expect(204, ask(open("/api/helper/done", SOON), done, null));
    }

    /**
     * Asks for an order, and waits as long as the board holds the question. {@code asked} runs once
     * there is nothing left to do but to wait.
     */
    Answer next(int version, int hold, Runnable asked) throws IOException, Problem, Revoked {
        String path = "/api/helper/next?v=" + version + "&wait=" + hold;
        HttpURLConnection connection = open(path, hold + 30);
        synchronized (this) {
            waiting = connection;
        }
        try {
            Answer answer = ask(connection, null, asked);
            return answer.status == 204 ? answer : expect(200, answer);
        } finally {
            synchronized (this) {
                waiting = null;
            }
        }
    }

    /** Ends the wait for an order, from another thread, and every other one until {@link #pickUp}. */
    synchronized void hangUp() {
        hungUp = true;
        if (waiting != null) waiting.disconnect();
    }

    /** Whoever asks has taken note of why it was hung up. */
    synchronized void pickUp() {
        hungUp = false;
    }

    /** From now on nothing is asked any more. */
    synchronized void close() {
        closed = true;
        hangUp();
    }

    private synchronized boolean isOver(HttpURLConnection connection) {
        return closed || hungUp && connection == waiting;
    }

    private HttpURLConnection open(String path, int seconds) throws IOException {
        // The board is in the home network. Looking for a proxy only takes time.
        URL url = URI.create(address + path).toURL();
        HttpURLConnection connection = (HttpURLConnection) url.openConnection(Proxy.NO_PROXY);
        connection.setConnectTimeout(1000 * SOON);
        connection.setReadTimeout(1000 * seconds);
        connection.setInstanceFollowRedirects(false);
        connection.setUseCaches(false);
        // After the device has slept, a connection that was kept would be a dead one.
        connection.setRequestProperty("Connection", "close");
        if (key != null) connection.setRequestProperty("Authorization", "Bearer " + key);
        return connection;
    }

    private Answer ask(HttpURLConnection connection, String body, Runnable asked)
            throws IOException, Revoked, Problem {
        try {
            if (body != null) {
                byte[] bytes = body.getBytes(StandardCharsets.UTF_8);
                connection.setDoOutput(true);
                connection.setFixedLengthStreamingMode(bytes.length);
                connection.setRequestProperty("Content-Type", "application/json");
                try (OutputStream out = connection.getOutputStream()) {
                    out.write(bytes);
                }
            } else {
                connection.connect();
            }
            // While it is dialling, hanging up does nothing.
            if (isOver(connection)) throw new IOException("hung up");
            if (asked != null) asked.run();
            int status = connection.getResponseCode();
            if (status == 401) throw new Revoked();
            long sent = connection.getHeaderFieldDate("Date", 0);
            try (InputStream in =
                    status < 400 ? connection.getInputStream() : connection.getErrorStream()) {
                return new Answer(status, in == null ? "" : read(in), sent);
            }
        } finally {
            connection.disconnect();
        }
    }

    private static String read(InputStream in) throws IOException, Problem {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] some = new byte[8192];
        for (int count = in.read(some); count >= 0; count = in.read(some)) {
            out.write(some, 0, count);
            if (out.size() > LIMIT) throw new Problem("Die Antwort des Boards ist zu lang");
        }
        return new String(out.toByteArray(), StandardCharsets.UTF_8);
    }

    private static Answer expect(int status, Answer answer) throws Problem {
        if (answer.status == status) return answer;
        if (answer.status >= 300 && answer.status < 400) {
            throw new Problem("Das Board schickt den Helfer woanders hin");
        }
        throw new Problem("Das Board antwortet anders als erwartet (" + answer.status + ")");
    }

    /** A text from the board that is meant for the screen. */
    private static String line(String text) {
        String line = text.replaceAll("[\\p{Cc}\\s]+", " ").trim();
        return line.length() > 200 ? line.substring(0, 200) : line;
    }

    /** What is wrong with the connection, for people who have never heard of a socket. */
    static String why(IOException e) {
        for (Throwable cause = e; cause != null; cause = cause.getCause()) {
            if (cause instanceof UnknownHostException) {
                return "Die Adresse des Boards ist in diesem Netz nicht bekannt";
            }
            if (cause instanceof CertificateException || cause instanceof SSLPeerUnverifiedException) {
                return "Das Zertifikat des Boards gilt nicht";
            }
        }
        return "Das Board antwortet nicht";
    }
}
