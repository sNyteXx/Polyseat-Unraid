package polyseat.helper;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** What there is on this device, and what is missing before orders can be carried out. */
final class Condition {
    /** Moonlight, and Artemis, which can be installed next to it. */
    static final String[] PACKAGES = {"com.limelight", "com.limelight.noir"};

    /** The Moonlights with their versions, the one that is used first. */
    final Map<String, String> moonlight = new LinkedHashMap<>();
    /** Nothing gets to the front from the background without this. */
    final boolean overlay;
    /** Without this Android holds back the network while the device sleeps, and orders with it. */
    final boolean battery;
    final boolean notify;

    /** {@code chosen} is the package that somebody has decided for, or null. */
    Condition(Map<String, String> installed, String chosen, boolean overlay, boolean battery,
            boolean notify) {
        if (installed.containsKey(chosen)) moonlight.put(chosen, installed.get(chosen));
        for (String name : PACKAGES) {
            if (installed.containsKey(name)) moonlight.put(name, installed.get(name));
        }
        this.overlay = overlay;
        this.battery = battery;
        this.notify = notify;
    }

    /** The package that orders are carried out with. Null if there is none. */
    String used() {
        return moonlight.isEmpty() ? null : moonlight.keySet().iterator().next();
    }

    List<String> missing() {
        List<String> missing = new ArrayList<>();
        if (moonlight.isEmpty()) missing.add("moonlight");
        if (!overlay) missing.add("overlay");
        if (!battery) missing.add("battery");
        if (!notify) missing.add("notify");
        return missing;
    }

    /** What the board gets to know about it. */
    String hello(int version, String model, String system) {
        List<String> versions = new ArrayList<>();
        for (Map.Entry<String, String> one : moonlight.entrySet()) {
            versions.add(one.getKey() + " " + one.getValue());
        }
        Map<String, Object> hello = new LinkedHashMap<>();
        hello.put("v", version);
        hello.put("kind", "android");
        hello.put("model", model);
        hello.put("system", system);
        hello.put("moonlight", versions);
        hello.put("missing", missing());
        return Json.write(hello);
    }
}
