package polyseat.helper;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import javax.net.ServerSocketFactory;
import javax.net.ssl.SSLServerSocket;
import javax.net.ssl.SSLServerSocketFactory;

/**
 * A board that is made up. It speaks real HTTPS and does with a question what the test says. The
 * server that Java brings along would add a date to its answers, which not every board does.
 */
final class Server {
    /** A request, and the way to answer it. */
    final class Request {
        /** The last part of the path: hello, next, done or join. */
        String what;
        String query;
        String head;
        String body;
        private Socket socket;

        void answer(int status, String text, String... headers) throws IOException {
            byte[] body = text.getBytes(StandardCharsets.UTF_8);
            StringBuilder out = new StringBuilder("HTTP/1.1 " + status + " Whatever\r\n");
            for (String header : headers) out.append(header).append("\r\n");
            if (status != 204) out.append("Content-Length: ").append(body.length).append("\r\n");
            out.append("Connection: close\r\n\r\n");
            socket.getOutputStream().write(out.toString().getBytes(StandardCharsets.UTF_8));
            socket.getOutputStream().write(body);
            socket.close();
        }

        /** Waits until the other side has hung up. */
        void gone() throws IOException {
            socket.setSoTimeout(5000);
            try {
                if (socket.getInputStream().read() >= 0) throw new AssertionError("still talking");
            } catch (java.net.SocketTimeoutException e) {
                throw new AssertionError("still there");
            } catch (IOException e) {
                // It did not say goodbye. Gone is gone.
            }
        }
    }

    final SSLServerSocket socket;
    /** What the test answers itself. */
    final BlockingQueue<Request> questions = new LinkedBlockingQueue<>();
    /** What was answered with {@link #status}, or 204. */
    final BlockingQueue<Request> said = new LinkedBlockingQueue<>();
    final Map<String, Integer> status = new ConcurrentHashMap<>();
    /** Goes along with every answer that the test does not give itself. */
    volatile String[] headers = {};

    Server() throws IOException {
        ServerSocketFactory factory = SSLServerSocketFactory.getDefault();
        socket = (SSLServerSocket) factory.createServerSocket(0);
        Thread thread = new Thread(this::listen, "server");
        thread.setDaemon(true);
        thread.start();
    }

    String address() {
        return "https://localhost:" + socket.getLocalPort();
    }

    Request question() throws InterruptedException {
        return soon(questions, "question");
    }

    Request said(String what) throws InterruptedException {
        Request request = soon(said, what);
        Tests.is(what, request.what);
        return request;
    }

    static <T> T soon(BlockingQueue<T> queue, String what) throws InterruptedException {
        T next = queue.poll(10, TimeUnit.SECONDS);
        if (next == null) throw new AssertionError("nothing came: " + what);
        return next;
    }

    private void listen() {
        while (!socket.isClosed()) {
            try {
                Socket one = socket.accept();
                Thread thread = new Thread(() -> serve(one), "request");
                thread.setDaemon(true);
                thread.start();
            } catch (IOException e) {
                return;
            }
        }
    }

    private void serve(Socket one) {
        try {
            Request request = new Request();
            request.socket = one;
            InputStream in = one.getInputStream();
            ByteArrayOutputStream head = new ByteArrayOutputStream();
            while (!head.toString("UTF-8").endsWith("\r\n\r\n")) {
                int next = in.read();
                if (next < 0) return;
                head.write(next);
            }
            request.head = head.toString("UTF-8");
            int length = 0;
            for (String line : request.head.split("\r\n")) {
                if (line.toLowerCase().startsWith("content-length:")) {
                    length = Integer.parseInt(line.substring(15).trim());
                }
            }
            byte[] body = new byte[length];
            for (int at = 0; at < length; at += in.read(body, at, length - at)) continue;
            request.body = new String(body, StandardCharsets.UTF_8);
            String[] target = request.head.split(" ")[1].split("\\?", 2);
            request.what = target[0].substring(target[0].lastIndexOf('/') + 1);
            request.query = target.length > 1 ? target[1] : "";
            if (request.what.equals("next") || request.what.equals("join")) {
                questions.add(request);
                return;
            }
            // First the answer, so that nobody can be surprised by it afterwards.
            request.answer(status.getOrDefault(request.what, 204), "{}", headers);
            said.add(request);
        } catch (IOException e) {
            // A test that hangs up looks like this.
        }
    }
}
