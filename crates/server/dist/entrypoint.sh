#!/bin/sh
# The start of the Docker image (ENTRYPOINT in the Dockerfile, D-H-9). What stands after the image name:
#   nothing, or flags (--auth keys ...)     the server on the store in /data, with these flags added
#   demo [flags]                            the demo, on the same addresses; its samples are not in /data
#   a sub-command (keygen, import, ...)     the sub-command, with its own flags only
# 0.0.0.0: in a container the published ports reach the server only so; the Dockerfile says what keeps it closed.
# `exec`: the server gets the SIGTERM of `docker stop`, and the health check finds it by its name.
listen='--http-addr 0.0.0.0:4318 --grpc-addr 0.0.0.0:4317 --allowed-host localhost'
# shellcheck disable=SC2086 # $listen: five flags and values with no space in them
case "${1:-}" in
  '' | -*) exec magpie-server --dir /data $listen "$@" ;;
  demo)
    shift
    # The demo store is under HOME, which is /data in the image: a real store needs that folder empty.
    HOME=/tmp exec magpie-server demo $listen "$@"
    ;;
  *) exec magpie-server "$@" ;;
esac
