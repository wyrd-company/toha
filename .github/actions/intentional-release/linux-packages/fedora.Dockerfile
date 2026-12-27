FROM fedora:latest@sha256:a7d72ba2745b100a3351087472e5ee7b2450af7cf331e7673007e3817612839c AS small
RUN dnf -y install systemd curl ca-certificates dnf5-plugins

FROM small AS full
RUN dnf -y group install core
