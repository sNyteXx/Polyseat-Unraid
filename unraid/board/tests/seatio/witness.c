// The other programs of a seat, for the seatio test. Written against libwayland on purpose: what the crate sends is judged
// by a client that shares no code with it.
//
//   witness window APP_ID [WORD...]   a window in four colours that writes down every input event it gets; with "hold" it
//                                     locks the pointer and moves only while it has the keyboard, as gamescope does; with
//                                     "slow" it takes a while to take up a new device, as a busy game does; with "late" it
//                                     fills the screen only after sway has stopped waiting for it, as a starting game does
//   witness keymaps                   no window; keeps its wl_keyboard for good, the way MangoHud does
//   witness keyboard LAYOUT           another virtual keyboard, done right; a line on stdin types that evdev code
//   witness late LAYOUT               a virtual keyboard whose keymap comes 300 ms late: the mistake this is all about
//   witness bare                      a virtual keyboard that never gets a keymap, and stays
//   witness socket PATH [stay]        leaves a dead socket behind, or listens on it without being a compositor
//   witness pads DIR                  tries a file when something happens to it in DIR and at no other time, which is all
//                                     that SDL and Wine learn of controllers in a sandbox
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/inotify.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>
#include <wayland-client.h>

#include "pointer-constraints-unstable-v1.h"
#include "relative-pointer-unstable-v1.h"
#include "virtual-keyboard-unstable-v1.h"
#include "xdg-shell.h"

static struct wl_display *display;
static struct wl_compositor *compositor;
static struct wl_shm *shm;
static struct xdg_wm_base *wm_base;
static struct wl_seat *seat;
static struct wl_keyboard *keyboard;
static struct wl_pointer *pointer;
static struct zwp_relative_pointer_manager_v1 *relative_manager;
static struct zwp_pointer_constraints_v1 *constraints;
static struct zwp_locked_pointer_v1 *pointer_lock;
static struct zwp_virtual_keyboard_manager_v1 *virtual_manager;
static struct wl_surface *surface;
static struct wl_buffer *buffer;
static int shown_width, shown_height;
static bool keeps_keyboard, holds_pointer, has_pointer, has_keys, slow, late_size;

static void die(const char *what) {
	fprintf(stderr, "witness: %s: %s\n", what, strerror(errno));
	exit(1);
}

// ---- keyboard: a keymap is mapped the way every client does it, and an empty one is called out

static void keymap(void *data, struct wl_keyboard *k, uint32_t format, int32_t fd, uint32_t size) {
	char *text = mmap(NULL, size, PROT_READ, MAP_PRIVATE, fd, 0);
	bool good = text != MAP_FAILED && format == WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1 && size > 100 && strncmp(text, "xkb_keymap", 10) == 0;
	printf("keymap %u %u %s\n", format, size, good ? "good" : "EMPTY");
	if (text != MAP_FAILED) munmap(text, size);
	close(fd);
}
static void key_enter(void *data, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s, struct wl_array *keys) {
	has_keys = true;
	printf("enter %zu\n", keys->size / sizeof(uint32_t));
}
static void key_leave(void *data, struct wl_keyboard *k, uint32_t serial, struct wl_surface *s) {
	has_keys = false;
	printf("leave\n");
}
static void key(void *data, struct wl_keyboard *k, uint32_t serial, uint32_t when, uint32_t code, uint32_t state) {
	printf("key %u %u\n", code, state);
}
static void modifiers(void *data, struct wl_keyboard *k, uint32_t serial, uint32_t depressed, uint32_t latched, uint32_t locked,
		uint32_t group) {
	printf("modifiers %u %u %u %u\n", depressed, latched, locked, group);
}
static void repeat_info(void *data, struct wl_keyboard *k, int32_t rate, int32_t delay) {}
static const struct wl_keyboard_listener keyboard_listener = {keymap, key_enter, key_leave, key, modifiers, repeat_info};

// ---- pointer

static void ptr_enter(void *d, struct wl_pointer *p, uint32_t serial, struct wl_surface *s, wl_fixed_t x, wl_fixed_t y) {
	printf("pointer enter %.2f %.2f\n", wl_fixed_to_double(x), wl_fixed_to_double(y));
}
static void ptr_leave(void *d, struct wl_pointer *p, uint32_t serial, struct wl_surface *s) { printf("pointer leave\n"); }
static void ptr_motion(void *d, struct wl_pointer *p, uint32_t when, wl_fixed_t x, wl_fixed_t y) {
	printf("pointer motion %.2f %.2f\n", wl_fixed_to_double(x), wl_fixed_to_double(y));
}
static void ptr_button(void *d, struct wl_pointer *p, uint32_t serial, uint32_t when, uint32_t button, uint32_t state) {
	printf("pointer button %u %u\n", button, state);
}
static void ptr_axis(void *d, struct wl_pointer *p, uint32_t when, uint32_t axis, wl_fixed_t value) {
	printf("pointer axis %u %.2f\n", axis, wl_fixed_to_double(value));
}
static void ptr_frame(void *d, struct wl_pointer *p) { printf("pointer frame\n"); }
static void ptr_source(void *d, struct wl_pointer *p, uint32_t source) { printf("pointer source %u\n", source); }
static void ptr_stop(void *d, struct wl_pointer *p, uint32_t when, uint32_t axis) { printf("pointer stop %u\n", axis); }
static void ptr_discrete(void *d, struct wl_pointer *p, uint32_t axis, int32_t n) { printf("pointer discrete %u %d\n", axis, n); }
static void ptr_value120(void *d, struct wl_pointer *p, uint32_t axis, int32_t n) { printf("pointer value120 %u %d\n", axis, n); }
static void ptr_direction(void *d, struct wl_pointer *p, uint32_t axis, uint32_t direction) {}
static const struct wl_pointer_listener pointer_listener = {.enter = ptr_enter, .leave = ptr_leave, .motion = ptr_motion,
	.button = ptr_button, .axis = ptr_axis, .frame = ptr_frame, .axis_source = ptr_source, .axis_stop = ptr_stop,
	.axis_discrete = ptr_discrete, .axis_value120 = ptr_value120, .axis_relative_direction = ptr_direction};

static void relative(void *d, struct zwp_relative_pointer_v1 *p, uint32_t hi, uint32_t lo, wl_fixed_t dx, wl_fixed_t dy,
		wl_fixed_t ux, wl_fixed_t uy) {
	printf("relative %.2f %.2f %.2f %.2f\n", wl_fixed_to_double(dx), wl_fixed_to_double(dy), wl_fixed_to_double(ux),
		wl_fixed_to_double(uy));
	if (has_pointer && has_keys) printf("moved %.2f %.2f\n", wl_fixed_to_double(ux), wl_fixed_to_double(uy));
}
static const struct zwp_relative_pointer_v1_listener relative_listener = {relative};

static void locked(void *d, struct zwp_locked_pointer_v1 *l) { has_pointer = true; }
static void unlocked(void *d, struct zwp_locked_pointer_v1 *l) { has_pointer = false; }
static const struct zwp_locked_pointer_v1_listener lock_listener = {locked, unlocked};

// ---- seat

static void capabilities(void *data, struct wl_seat *s, uint32_t caps) {
	printf("capabilities %u\n", caps);
	if (slow) usleep(30000);
	if ((caps & WL_SEAT_CAPABILITY_KEYBOARD) && !keyboard) {
		keyboard = wl_seat_get_keyboard(s);
		wl_keyboard_add_listener(keyboard, &keyboard_listener, NULL);
	} else if (!(caps & WL_SEAT_CAPABILITY_KEYBOARD) && keyboard && !keeps_keyboard) {
		wl_keyboard_release(keyboard);
		keyboard = NULL;
		has_keys = false;
	}
	if ((caps & WL_SEAT_CAPABILITY_POINTER) && !pointer) {
		pointer = wl_seat_get_pointer(s);
		wl_pointer_add_listener(pointer, &pointer_listener, NULL);
		if (relative_manager) {
			struct zwp_relative_pointer_v1 *r = zwp_relative_pointer_manager_v1_get_relative_pointer(relative_manager, pointer);
			zwp_relative_pointer_v1_add_listener(r, &relative_listener, NULL);
		}
		if (holds_pointer) {
			pointer_lock = zwp_pointer_constraints_v1_lock_pointer(constraints, surface, pointer, NULL,
				ZWP_POINTER_CONSTRAINTS_V1_LIFETIME_PERSISTENT);
			zwp_locked_pointer_v1_add_listener(pointer_lock, &lock_listener, NULL);
		}
	} else if (!(caps & WL_SEAT_CAPABILITY_POINTER) && pointer) {
		if (pointer_lock) zwp_locked_pointer_v1_destroy(pointer_lock);
		pointer_lock = NULL;
		has_pointer = false;
		wl_pointer_release(pointer);
		pointer = NULL;
	}
}
static void seat_name(void *data, struct wl_seat *s, const char *name) {}
static const struct wl_seat_listener seat_listener = {capabilities, seat_name};

// ---- window: red, green, blue and white quarters, exactly as large as sway says

static void draw(int width, int height) {
	if (width == shown_width && height == shown_height) return;
	size_t size = (size_t)width * height * 4;
	int fd = memfd_create("witness", MFD_CLOEXEC);
	if (fd < 0 || ftruncate(fd, size) < 0) die("memfd");
	uint32_t *px = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	if (px == MAP_FAILED) die("mmap");
	for (int y = 0; y < height; y++)
		for (int x = 0; x < width; x++)
			px[(size_t)y * width + x] = y < height / 2 ? (x < width / 2 ? 0xffff0000 : 0xff00ff00) : (x < width / 2 ? 0xff0000ff : 0xffffffff);
	munmap(px, size);
	struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, size);
	if (buffer) wl_buffer_destroy(buffer);
	buffer = wl_shm_pool_create_buffer(pool, 0, width, height, width * 4, WL_SHM_FORMAT_XRGB8888);
	wl_shm_pool_destroy(pool);
	close(fd);
	wl_surface_attach(surface, buffer, 0, 0);
	wl_surface_damage_buffer(surface, 0, 0, width, height);
	shown_width = width;
	shown_height = height;
	printf("size %d %d\n", width, height);
}

static int want_width, want_height;
static void configured(void *data, struct xdg_surface *xdg, uint32_t serial) {
	// sway waits 200 ms, and goes on with what it has.
	if (late_size && shown_width && want_width != shown_width) usleep(500000);
	xdg_surface_ack_configure(xdg, serial);
	draw(want_width > 0 ? want_width : 320, want_height > 0 ? want_height : 240);
	wl_surface_commit(surface);
}
static const struct xdg_surface_listener xdg_surface_listener = {configured};
static void toplevel_configure(void *data, struct xdg_toplevel *t, int32_t width, int32_t height, struct wl_array *states) {
	want_width = width;
	want_height = height;
}
static void toplevel_close(void *data, struct xdg_toplevel *t) {
	printf("close\n");
	exit(0);
}
static void toplevel_bounds(void *data, struct xdg_toplevel *t, int32_t w, int32_t h) {}
static void toplevel_wm(void *data, struct xdg_toplevel *t, struct wl_array *caps) {}
static const struct xdg_toplevel_listener toplevel_listener = {toplevel_configure, toplevel_close, toplevel_bounds, toplevel_wm};
static void ping(void *data, struct xdg_wm_base *w, uint32_t serial) { xdg_wm_base_pong(w, serial); }
static const struct xdg_wm_base_listener wm_base_listener = {ping};

// ---- registry

static void global(void *data, struct wl_registry *r, uint32_t name, const char *interface, uint32_t version) {
	if (strcmp(interface, wl_compositor_interface.name) == 0) compositor = wl_registry_bind(r, name, &wl_compositor_interface, 4);
	else if (strcmp(interface, wl_shm_interface.name) == 0) shm = wl_registry_bind(r, name, &wl_shm_interface, 1);
	else if (strcmp(interface, xdg_wm_base_interface.name) == 0) {
		wm_base = wl_registry_bind(r, name, &xdg_wm_base_interface, 1);
		xdg_wm_base_add_listener(wm_base, &wm_base_listener, NULL);
	} else if (strcmp(interface, zwp_relative_pointer_manager_v1_interface.name) == 0)
		relative_manager = wl_registry_bind(r, name, &zwp_relative_pointer_manager_v1_interface, 1);
	else if (strcmp(interface, zwp_pointer_constraints_v1_interface.name) == 0)
		constraints = wl_registry_bind(r, name, &zwp_pointer_constraints_v1_interface, 1);
	else if (strcmp(interface, zwp_virtual_keyboard_manager_v1_interface.name) == 0)
		virtual_manager = wl_registry_bind(r, name, &zwp_virtual_keyboard_manager_v1_interface, 1);
	else if (strcmp(interface, wl_seat_interface.name) == 0) seat = wl_registry_bind(r, name, &wl_seat_interface, version < 8 ? version : 8);
}
static void global_remove(void *data, struct wl_registry *r, uint32_t name) {}
static const struct wl_registry_listener registry_listener = {global, global_remove};

static void setup(void) {
	display = wl_display_connect(NULL);
	if (!display) die("no compositor");
	wl_registry_add_listener(wl_display_get_registry(display), &registry_listener, NULL);
	wl_display_roundtrip(display);
	if (!compositor || !shm || !seat || !wm_base || !virtual_manager || !constraints) {
		fprintf(stderr, "witness: the compositor lacks something\n");
		exit(1);
	}
}

static int run(void) {
	wl_display_roundtrip(display);
	printf("ready\n");
	while (wl_display_dispatch(display) >= 0) {}
	die("connection lost");
	return 1;
}

static int window(const char *app_id, char **words) {
	setup();
	for (; *words; words++) {
		holds_pointer |= strcmp(*words, "hold") == 0;
		slow |= strcmp(*words, "slow") == 0;
		late_size |= strcmp(*words, "late") == 0;
	}
	wl_seat_add_listener(seat, &seat_listener, NULL);
	surface = wl_compositor_create_surface(compositor);
	struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(wm_base, surface);
	xdg_surface_add_listener(xdg, &xdg_surface_listener, NULL);
	struct xdg_toplevel *top = xdg_surface_get_toplevel(xdg);
	xdg_toplevel_add_listener(top, &toplevel_listener, NULL);
	xdg_toplevel_set_app_id(top, app_id);
	xdg_toplevel_set_title(top, app_id);
	wl_surface_commit(surface);
	return run();
}

static int keymaps(void) {
	setup();
	keeps_keyboard = true;
	wl_seat_add_listener(seat, &seat_listener, NULL);
	return run();
}

static uint32_t now(void) {
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}

static int virtual_keyboard(const char *layout, bool late) {
	setup();
	char text[512];
	int size = snprintf(text, sizeof text,
		"xkb_keymap { xkb_keycodes { include \"evdev\" }; xkb_types { include \"complete\" }; "
		"xkb_compatibility { include \"complete\" }; xkb_symbols { include \"pc+%s+inet(evdev)\" }; };", layout) + 1;
	int fd = memfd_create("keymap", MFD_CLOEXEC);
	if (fd < 0 || write(fd, text, size) != size) die("memfd");
	struct zwp_virtual_keyboard_v1 *k = zwp_virtual_keyboard_manager_v1_create_virtual_keyboard(virtual_manager, seat);
	if (late) {
		wl_display_roundtrip(display);
		usleep(300000);
	}
	zwp_virtual_keyboard_v1_keymap(k, WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1, fd, size);
	if (wl_display_roundtrip(display) < 0) die("keymap refused");
	printf("ready\n");
	if (late) return 0;
	char line[32];
	while (fgets(line, sizeof line, stdin)) {
		uint32_t code = strtoul(line, NULL, 10);
		zwp_virtual_keyboard_v1_key(k, now(), code, 1);
		zwp_virtual_keyboard_v1_key(k, now(), code, 0);
		if (wl_display_roundtrip(display) < 0) die("key refused");
		printf("typed %u\n", code);
	}
	return 0;
}

static int bare_keyboard(void) {
	setup();
	zwp_virtual_keyboard_manager_v1_create_virtual_keyboard(virtual_manager, seat);
	return run();
}

static int socket_only(const char *path, bool stay) {
	struct sockaddr_un addr = {.sun_family = AF_UNIX};
	snprintf(addr.sun_path, sizeof addr.sun_path, "%s", path);
	int fd = socket(AF_UNIX, SOCK_STREAM, 0);
	if (fd < 0 || bind(fd, (struct sockaddr *)&addr, sizeof addr) < 0 || listen(fd, 8) < 0) die(path);
	printf("ready\n");
	if (stay) pause();
	return 0;
}

static int pads(const char *dir) {
	int watch = inotify_init1(IN_CLOEXEC);
	if (watch < 0 || inotify_add_watch(watch, dir, IN_CREATE | IN_DELETE | IN_MOVE | IN_ATTRIB) < 0) die(dir);
	printf("ready\n");
	char buffer[4096] __attribute__((aligned(__alignof__(struct inotify_event))));
	ssize_t size;
	while ((size = read(watch, buffer, sizeof buffer)) > 0) {
		const struct inotify_event *event;
		for (char *at = buffer; at < buffer + size; at += sizeof *event + event->len) {
			event = (const struct inotify_event *)at;
			if (event->len == 0) continue;
			if (event->mask & (IN_DELETE | IN_MOVED_FROM)) {
				printf("gone %s\n", event->name);
				continue;
			}
			char path[512];
			snprintf(path, sizeof path, "%s/%s", dir, event->name);
			struct stat about;
			int fd = open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC);
			const char *is = fd < 0 ? "refused" : fstat(fd, &about) == 0 && S_ISCHR(about.st_mode) ? "found" : "empty";
			printf("%s %s\n", is, event->name);
			if (fd >= 0) close(fd);
		}
	}
	die("inotify");
	return 1;
}

int main(int argc, char **argv) {
	setvbuf(stdout, NULL, _IOLBF, 0);
	const char *mode = argc > 1 ? argv[1] : "";
	if (strcmp(mode, "window") == 0 && argc >= 3) return window(argv[2], argv + 3);
	if (strcmp(mode, "keymaps") == 0) return keymaps();
	if (strcmp(mode, "keyboard") == 0 && argc == 3) return virtual_keyboard(argv[2], false);
	if (strcmp(mode, "late") == 0 && argc == 3) return virtual_keyboard(argv[2], true);
	if (strcmp(mode, "bare") == 0) return bare_keyboard();
	if (strcmp(mode, "socket") == 0 && argc >= 3) return socket_only(argv[2], argc > 3);
	if (strcmp(mode, "pads") == 0 && argc == 3) return pads(argv[2]);
	fprintf(stderr, "usage: see the top of witness.c\n");
	return 2;
}
