# The seat of the seatio test: a headless sway, a terminal and an X server, nothing of Polyseat.
#
# The two C programs are built here and against libwayland, not with the crate: a mistake in the crate's own Wayland code
# must not be able to hide itself.
FROM archlinux:latest AS build
RUN pacman -Syu --noconfirm --needed gcc pkgconf wayland wayland-protocols
COPY witness.c game.c virtual-keyboard-unstable-v1.xml /src/
RUN cd /src \
 && P=/usr/share/wayland-protocols \
 && for x in $P/stable/xdg-shell/xdg-shell.xml $P/unstable/relative-pointer/relative-pointer-unstable-v1.xml \
      $P/unstable/pointer-constraints/pointer-constraints-unstable-v1.xml virtual-keyboard-unstable-v1.xml; do \
      n=$(basename "$x" .xml); \
      wayland-scanner client-header "$x" "$n.h" && wayland-scanner private-code "$x" "$n.c" || exit 1; \
    done \
 && gcc -O1 -Wall -Wextra -Werror -Wno-unused-parameter -o witness witness.c xdg-shell.c relative-pointer-unstable-v1.c \
      pointer-constraints-unstable-v1.c virtual-keyboard-unstable-v1.c $(pkg-config --cflags --libs wayland-client) \
 && gcc -O1 -Wall -Wextra -Werror -o game game.c

FROM archlinux:latest
# sway carries a file capability that a container without SYS_NICE may not even start it with.
RUN pacman -Syu --noconfirm --needed sway foot xorg-xwayland xterm ttf-dejavu util-linux iproute2 \
      mangohud vulkan-swrast vulkan-tools \
 && rm -rf /var/cache/pacman/pkg/* /var/lib/pacman/sync/* \
 && setcap -r /usr/bin/sway \
 && useradd -m -u 1000 player
COPY --from=build /src/witness /src/game /usr/local/bin/
RUN ln -s game /usr/local/bin/steam && ln -s game /usr/local/bin/reaper
