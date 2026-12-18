# Security

Utilify installs a helper that runs as root (`utilify-fanhelper`, see Install
in the README), so reports about it matter most: anything that lets a
non-admin user reach its socket, makes it write SMC keys other than fan modes
and target speeds, or leaves the fans off automatic after Utilify has gone.
Problems in the app, `utilifyctl`, the download manager or `install.sh` are
welcome too.

## Reporting

Please don't open a public issue for a vulnerability. Use "Report a
vulnerability" under this repository's Security tab, which sends the report
privately. Say what you found, how to reproduce it, and which commit you
tested.

## Versions

There are no releases yet. Fixes go to `main`, so that's the only version
that gets them.
