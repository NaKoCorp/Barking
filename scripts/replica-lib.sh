# shellcheck shell=bash
# Copies of secret files between the Docker volumes of two servers, shared by
# scripts/relay-replica.sh and scripts/fleet.sh. Sourced, never run. Bash 3.2.
#
# The files go from a container on the source to a container on the target
# through this machine's memory (ssh -> pipe -> ssh): they never touch its
# disk. Only SHA-256 sums are compared here.

# Same pinned base as docker/node.Dockerfile and scripts/stack-init.sh.
REPLICA_ALPINE="alpine:3.24.4@sha256:f59abe656b692d901e184be3445e084786602108599d2a51d229c0f5a48c71bf"
# The containers' user (deploy/compose.yaml images).
REPLICA_UID=65532

# ssh in batch mode (fails instead of asking for a password).
replica_ssh() { local h="$1"; shift; ssh -o BatchMode=yes -o ConnectTimeout=10 -- "$h" "$@"; }

# Streams FILE... (files or directories, relative to the volume's root) from
# SRC_VOLUME on SRC_SSH to DST_VOLUME on DST_SSH: owned by the container
# user, directories mode 700, files mode 600.
stream_files() { # SRC_SSH SRC_VOLUME DST_SSH DST_VOLUME FILE...
  local src="$1" sv="$2" dst="$3" dv="$4"
  shift 4
  replica_ssh "$src" "docker run --rm --network none -v $sv:/v:ro $REPLICA_ALPINE sh -c 'cd /v && tar -cf - $*'" </dev/null \
    | replica_ssh "$dst" "docker run --rm -i --network none --user 0:0 -v $dv:/v $REPLICA_ALPINE sh -c 'cd /v && tar --numeric-owner -xpf - && chown -R $REPLICA_UID:$REPLICA_UID . && chmod 700 . && find $* -type d -exec chmod 700 {} + && find $* -type f -exec chmod 600 {} +'"
}

# Prints `<sha256>  <file>` for FILE... in VOLUME on SSH, sorted by file,
# computed in a container there. A FILE ending in / is a directory: every
# file under it. Fails if a file is missing.
volume_hashes() { # SSH VOLUME FILE...
  local h="$1" v="$2" plain="" dirs="" f out
  shift 2
  for f in "$@"; do
    case "$f" in */) dirs="$dirs $f" ;; *) plain="$plain $f" ;; esac
  done
  [ -z "$dirs" ] || plain="$plain \$(find$dirs -type f | sort)"
  out="$(replica_ssh "$h" "docker run --rm --network none -v $v:/v:ro $REPLICA_ALPINE sh -c 'cd /v && sha256sum$plain'" </dev/null)" \
    || return 1
  printf '%s\n' "$out" | sed 's#//*#/#g' | sort -k 2
}

# True if FILE... hash the same in both volumes (see volume_hashes).
same_hashes() { # SRC_SSH SRC_VOLUME DST_SSH DST_VOLUME FILE...
  local a b src="$1" sv="$2" dst="$3" dv="$4"
  shift 4
  a="$(volume_hashes "$src" "$sv" "$@")" || return 1
  b="$(volume_hashes "$dst" "$dv" "$@")" || return 1
  [ -n "$a" ] && [ "$a" = "$b" ]
}
