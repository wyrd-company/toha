FROM debian:stable@sha256:ff3b1776d1a6a29b419a61ce259cbdfbaf39bf72f4341127efe214cf96d16dbf AS small
# systemd-sysv provides /sbin/init, which the systemd package leaves out.
# policy-rc.d keeps packages from starting their services in Debian's image.
# An ordinary system does not have it.
RUN apt-get update \
  && apt-get install -y --no-install-recommends systemd systemd-sysv curl ca-certificates \
  && rm -f /usr/sbin/policy-rc.d

FROM small AS full
RUN apt-cache dumpavail \
  | awk '/^Package: / {p=$2} /^Priority: (required|important)$/ {print p}' \
  | sort -u \
  | xargs -r apt-get install -y
