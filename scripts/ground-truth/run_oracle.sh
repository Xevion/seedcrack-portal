#!/usr/bin/env bash
# Build and run tests/java/StrongholdDrawOracle.java against the local 1.21.11 game jars.
#
# usage: run_oracle.sh build
#        run_oracle.sh run [oracle options]   (see the options parsed in StrongholdDrawOracle.main)
#
# env: ORACLE_WORK  scratch dir for the build, libraries and worlds (default /tmp/seedcrack-oracle)
#      JAVA_HOME    a Java 21 JDK (default: the mise temurin-21 install)
#      XMX          heap for the run (default 10G)
#      MC_JAR       Mojang-named merged game jar (default: the loom cache)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
work="${ORACLE_WORK:-/tmp/seedcrack-oracle}"
java_home="${JAVA_HOME:-$HOME/.local/share/mise/installs/java/temurin-21}"
loom="$HOME/.gradle/caches/fabric-loom"
mc_jar="${MC_JAR:-$(ls "$loom"/minecraftMaven/net/minecraft/minecraft-merged/1.21.11-*/minecraft-merged-1.21.11-*[0-9].jar | head -n 1)}"
sources_jar="${mc_jar%.jar}-sources.jar"
server_jar="${SERVER_JAR:-$loom/1.21.11/minecraft-server.jar}"

classpath() {
    echo "$work/classes:$mc_jar:$(find "$work/lib/META-INF/libraries" -name '*.jar' | tr '\n' ':')"
}

build() {
    mkdir -p "$work"
    if [ ! -d "$work/lib/META-INF/libraries" ]; then
        unzip -q -o "$server_jar" 'META-INF/libraries/*' -d "$work/lib"
    fi
    rm -rf "$work/psrc" "$work/classes"
    mkdir -p "$work/classes"
    python3 -I "$root/scripts/ground-truth/oracle_patch.py" "$sources_jar" "$work/psrc"
    "$java_home/bin/javac" -nowarn -proc:none -encoding UTF-8 \
        -cp "$mc_jar:$(find "$work/lib/META-INF/libraries" -name '*.jar' | tr '\n' ':')" \
        -d "$work/classes" \
        $(find "$work/psrc" -name '*.java') \
        "$root/tests/java/oracle/Hooks.java" \
        "$root/tests/java/oracle/MineshaftHooks.java" \
        "$root/tests/java/oracle/FeatureHooks.java" \
        "$root/tests/java/StrongholdDrawOracle.java"
}

run() {
    local rundir="$work/run"
    mkdir -p "$rundir"
    if [ ! -f "$rundir/server.properties" ]; then
        cat >"$rundir/server.properties" <<'EOF'
online-mode=false
server-port=25999
enable-rcon=false
enable-query=false
view-distance=3
simulation-distance=2
max-tick-time=-1
level-seed=0
spawn-protection=0
EOF
        echo "eula=true" >"$rundir/eula.txt"
    fi
    cd "$rundir"
    exec "$java_home/bin/java" "-Xmx${XMX:-10G}" -cp "$(classpath)" StrongholdDrawOracle "$@"
}

case "${1:-}" in
    build) build ;;
    run) shift; run "$@" ;;
    *) echo "usage: $0 build | run [options]" >&2; exit 2 ;;
esac
