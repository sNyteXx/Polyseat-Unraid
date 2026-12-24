# The Android helper

A small app that opens Moonlight on an Android tablet or phone when the board says so, and ends the stream again without
touching the game. It switches the screen on for that, passes a lock that needs no PIN, and waits at one that does. It
asks the board for orders, with one request that stays open until there is one. Nothing on the device listens.

- **Install:** pair Moonlight or Artemis there with the seat once, by hand. Open the page on the device that the board
  has for it, install the APK from there, and tap the button that connects the two. The app shows which board that is
  and asks first. The code in the button is good once and turns into a key that can fetch orders for this device and
  nothing else. Then the app has a card for everything that is still missing, with a button that leads there.
- **Update:** install the newer APK over the older one. The key and the permissions stay, and it goes on by itself.
- **Remove:** uninstall it, and remove the device on the board, which is what makes its key worthless. "Trennen" in the
  app only makes the app forget it.
- **Log:** on its page, under "Zuletzt", with a line for every order and for every change of the connection. It begins
  anew at 100 KB. The key is not in it.
- **What it leaves on the device:** nothing.
- **If both Moonlights are there:** choose one in the app. The seat has to be paired with that one.

## On a Samsung tablet

1. "Automatische Sperre" refuses every APK that does not come from a store. It is on from the start on devices that came
   with One UI 6.1.1 or later. Switch it off to install and to update: Einstellungen → Sicherheit und Datenschutz →
   Automatische Sperre. In between it may be on, and it can do that by itself after half an hour. ([Samsung][blocker])
2. Install the APK and connect, as above. The first time Android leads to "Unbekannte Apps installieren", where the
   browser has to be allowed to do that. Play Protect may want to scan the app first, because it has never seen it.
   ([TechBone][unknown], [Google][scan])
3. Card "Am Anfang anzeigen", which is Samsung's name for "Über anderen Apps einblenden": open the list and switch
   "Polyseat-Helfer" on. By hand it is under Einstellungen → Apps → three dots → Spezieller Zugriff.
   ([TechBone][ontop])
4. If that switch is grey, tap it once anyway. Since Android 15 an app that came as a file gets this permission only
   after "Eingeschränkte Einstellungen zulassen", and that shows up in the App-Info, behind the three dots, when it has
   been refused once. An update keeps it. ([Google][restricted])
5. Cards "Vom Stromsparen ausnehmen" and "Benachrichtigung erlauben": say yes to what Android asks.
6. Card "Nie im Standby": open the list, tap the plus, add "Polyseat-Helfer". By hand it is under Einstellungen → Akku →
   Grenzen der Hintergrundnutzung → "Apps, die nie im Standby sind". Since One UI 6 Samsung [promises][sleeping] to
   leave services like this one alone, so this is only to be sure. ([Samsung][never])

## What it cannot do

- **See what is on the screen.** The permission for that shows everything that is ever used on the device, which is too
  much for this. So "leave" goes to the home screen whenever the device is in use, whatever it shows, and does nothing
  while the screen is off or locked: there is no stream then.
- **Tell whether the stream came up.** Its answer only says that Moonlight is in front. If something goes wrong after
  that, Moonlight has a message on the device.
- **Leave a stream that somebody has shrunk to a small window.** Moonlight goes on in there, whatever is in front.
- **Work before the first unlock after a restart.** Until then Android keeps the storage closed that the key is in.
- **Come back when somebody has stopped it by force.** Then it has to be opened once. "Beenden" in the list of active
  apps is something else: after that it is back by itself in a quarter of an hour or so.

## What Android has to say

It runs on Android 14 and later (`minSdkVersion` 34). There everything exists that it uses, and nothing needs a second
way for older ones that nobody tests. It is made for Android 16 (`targetSdkVersion` 36), and Android 17 runs it by the
same rules. If it were made for 17, it would have to [ask][lan] before it may talk to the local network. Play Protect
[warns][protect] about apps that are more than two versions behind, and that is not before Android 19.

| Permission | What it is for |
|---|---|
| `INTERNET` | to ask the board |
| `ACCESS_NETWORK_STATE` | to notice another network. No open request survives that |
| `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_SPECIAL_USE` | to stay in the background with the request open. The other kinds of service are for something else, or [end after six hours][services] |
| `RECEIVE_BOOT_COMPLETED` | to be there again after a restart |
| `WAKE_LOCK` | to stay awake for the seconds that an order takes, and while it connects |
| `SYSTEM_ALERT_WINDOW` | lets an app that nobody has open [open something][background]. It never draws over anything |
| `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` | to ask for the exemption. Without it there is [no network][doze] while the device sleeps |
| `POST_NOTIFICATIONS` | for the one notification which says that it runs |

Two more things to know:

- An app that nobody uses for some months is [put aside][hibernation] until somebody opens it. Every order that opens
  Moonlight counts as use.
- From 2027 on, one region after the other, Android wants to know who made an app before it installs or updates it. The
  ways out are adb, a [switch][verification] in the developer options that takes a day, once, or a
  [free account][limited] for up to 50 devices.

## Build

`build.sh OUT.apk` needs the Android SDK (`ANDROID_HOME`, the newest build tools and platform in there are taken) and a
JDK, 17 or later. No Gradle, no libraries. The same sources, key, SDK and JDK give the same file, byte by byte.

```sh
openssl rand -base64 24 >helper.pass
keytool -genkeypair -alias helper -keyalg RSA -keysize 3072 -validity 20000 -dname "CN=Polyseat helper" \
    -storetype PKCS12 -keystore helper.p12 -storepass:file helper.pass
APK_KEY=helper.p12 APK_KEY_PASS=helper.pass ./build.sh polyseat-helper.apk
```

Keep that key, and keep it out of this repository. Android takes an update only from whoever has signed the version
before, so with another key everybody has to uninstall the app first. Without `APK_KEY` the script makes one up next to
the APK, which is good for tests and for nothing else.

The version is `android:versionCode` in `AndroidManifest.xml`. It is also the `v` that the board gets.

## Test it after a change

- `test.sh` needs a JDK and some seconds: links, orders, answers, pauses, and the loop against a board that is made up.
  The board's own `tests/service.sh` lets the same loop talk with the real one.
- `device-test.sh` needs an emulator that runs, python3, openssl, and about seven minutes: the whole app against a board
  and a Moonlight that are made up, with the screen off, in deep sleep, behind both kinds of lock, after a restart, an
  update and a crash, and with the network and the board gone for a while. For this it builds an app that trusts a
  certificate authority of its own. `build.sh` does not do that with a real key.

What needs Android and what does not is kept apart, so that the first of them can test most of it: `Loop`, `Board`,
`Order`, `Invitation`, `Condition`, `Json`, `Store` and `Journal` know nothing of Android.

So far the whole app has only run on an emulator with Android 15: with the stand-ins, and with the real Moonlight 12.2
and Artemis 20.2.6, which had no host there. A real tablet, with Samsung's own way to sleep and to lock, is still to
come.

[blocker]: https://www.samsung.com/de/support/mobile-devices/schutze-dein-galaxy-gerat-mit-der-neuen-automatischen-sperrfunktion/
[unknown]: https://www.techbone.de/samsung/galaxy/unbekannte-apps-installieren
[scan]: https://support.google.com/googleplay/answer/2812853?hl=de
[ontop]: https://www.techbone.de/samsung/galaxy/ueber-anderen-apps-einblenden
[restricted]: https://support.google.com/android/answer/12623953?hl=de
[sleeping]: https://developer.samsung.com/mobile/app-management.html
[never]: https://www.samsung.com/de/support/mobile-devices/wie-optimiere-ich-die-akkulaufzeit-meines-galaxy-smartphones/
[lan]: https://developer.android.com/privacy-and-security/local-network-permission
[protect]: https://developers.google.com/android/play-protect/warning-dev-guidance
[services]: https://developer.android.com/develop/background-work/services/fgs/timeout
[background]: https://developer.android.com/guide/components/activities/background-starts
[doze]: https://developer.android.com/training/monitoring-device-state/doze-standby
[hibernation]: https://developer.android.com/topic/performance/app-hibernation
[verification]: https://developer.android.com/developer-verification/guides/faq
[limited]: https://developer.android.com/developer-verification/guides/limited-distribution
