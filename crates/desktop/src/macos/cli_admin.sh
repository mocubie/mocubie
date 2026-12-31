# Embedded by cli.rs. Recheck the paths after macOS grants authorization.
set -eu
unset CDPATH
target=/Applications/Mocubie.app/Contents/MacOS/mocubie
cd /usr
for part in local bin; do
    [ ! -L "$part" ]
    if [ "$action" = install ] && [ ! -e "$part" ]; then
        /bin/mkdir -m 755 "$part"
    fi
    cd -P "$part"
    # Never perform a privileged unlink in a user-controlled directory.
    [ "$(/usr/bin/stat -f %u .)" = 0 ]
    mode=$(/usr/bin/stat -f %Lp .)
    [ $((0$mode & 022)) = 0 ]
done
case "$action" in
    install)
        [ ! -L "$target" ] && [ -f "$target" ] && [ -x "$target" ] || exit 1
        # Use the source basename and no force flag, even if a directory appeared.
        /bin/ln -s "$target" .
        ;;
    remove)
        [ -L mocubie ]
        [ "$(/usr/bin/readlink -n mocubie && printf .)" = "$target." ]
        /bin/unlink mocubie
        ;;
    *) exit 1 ;;
esac
