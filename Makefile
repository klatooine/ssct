PREFIX  ?= /usr/local
DESTDIR ?=
BINDIR  := $(PREFIX)/bin
DATADIR := $(PREFIX)/share
UNITDIR := $(PREFIX)/lib/systemd/user

.PHONY: build install uninstall

build:
	cargo build --release --locked

install: build
	install -Dm755 target/release/ssct $(DESTDIR)$(BINDIR)/ssct
	install -Dm644 data/io.github.ssct.desktop $(DESTDIR)$(DATADIR)/applications/io.github.ssct.desktop
	install -Dm644 data/io.github.ssct.svg $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.ssct.svg
	install -d $(DESTDIR)$(UNITDIR)
	sed 's|@BINDIR@|$(BINDIR)|' data/ssct.service > $(DESTDIR)$(UNITDIR)/ssct.service
	chmod 644 $(DESTDIR)$(UNITDIR)/ssct.service
	install -Dm644 LICENSE $(DESTDIR)$(DATADIR)/licenses/ssct/LICENSE

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/ssct \
	      $(DESTDIR)$(DATADIR)/applications/io.github.ssct.desktop \
	      $(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/io.github.ssct.svg \
	      $(DESTDIR)$(UNITDIR)/ssct.service
	rm -rf $(DESTDIR)$(DATADIR)/licenses/ssct
