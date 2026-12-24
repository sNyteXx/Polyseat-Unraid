// Stand-ins for Steam and for games, for the seatio test: what counts is who starts whom, what they are called, and what
// they do when they are asked to end. The name this is started by says who it is:
//
//   steam COMMAND...                           starts a helper of its own and then the command, and stays
//   reaper SteamLaunch AppId=N -- COMMAND...   as Steam's own: every orphan below it becomes its child, and it ends after
//                                              the last of them
//   game WORD...                               one process per word, then waits for all of them:
//       plain      ends on TERM
//       stubborn   ignores TERM
//       orphan     detaches itself completely: a session of its own, and its parent gone
//       hydra      starts another process when it gets TERM, and ends
#define _GNU_SOURCE
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/wait.h>
#include <unistd.h>

static void rest(void) {
	for (;;) pause();
}

static void head(int sig) {
	(void)sig;
	if (fork() == 0) {
		// Blocked while this runs, and it would stay so for the child.
		sigset_t term;
		sigemptyset(&term);
		sigaddset(&term, SIGTERM);
		signal(SIGTERM, SIG_DFL);
		prctl(PR_SET_NAME, "hydra2");
		sigprocmask(SIG_UNBLOCK, &term, NULL);
		rest();
	}
	_exit(0);
}

static void play(const char *word) {
	if (fork() != 0) return;
	prctl(PR_SET_NAME, word);
	signal(SIGTERM, SIG_DFL);
	if (strcmp(word, "stubborn") == 0) signal(SIGTERM, SIG_IGN);
	if (strcmp(word, "hydra") == 0) signal(SIGTERM, head);
	if (strcmp(word, "orphan") == 0) {
		setsid();
		if (fork() != 0) _exit(0);
	}
	rest();
}

static void start(char **command) {
	if (fork() != 0) return;
	execvp(command[0], command);
	perror(command[0]);
	_exit(127);
}

static void wait_for_all(void) {
	while (wait(NULL) > 0) {}
}

int main(int argc, char **argv) {
	const char *name = strrchr(argv[0], '/');
	name = name ? name + 1 : argv[0];
	if (strcmp(name, "steam") == 0 && argc > 1) {
		play("steamwebhelper");
		start(argv + 1);
		for (;;) {
			wait_for_all();
			pause();
		}
	}
	if (strcmp(name, "reaper") == 0) {
		int at = 1;
		while (at < argc && strcmp(argv[at], "--") != 0) at++;
		if (at + 1 >= argc) return 2;
		prctl(PR_SET_CHILD_SUBREAPER, 1);
		start(argv + at + 1);
		wait_for_all();
		return 0;
	}
	for (int i = 1; i < argc; i++) play(argv[i]);
	wait_for_all();
	return 0;
}
