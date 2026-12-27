# The image of the server: the static binary and two empty directories, nothing else. No shell, no
# package, no certificate authority (docs/operating.md says how to give it the host's).
#
# The binary is built first, then put where this file looks for it (docs/operating.md, Install):
#   target/image/<amd64|arm64>/khairan-server

# The two directories the server writes to, empty. Each is a child of what is copied below: a builder
# may give `--chown` and `--chmod` to what is inside a copied directory and not to the directory.
FROM scratch AS empty
WORKDIR /data/khairan-server
WORKDIR /root/backup
WORKDIR /parents/var/lib

FROM scratch
ARG TARGETARCH
# The parents first, as the system's: they are not the server's.
COPY --from=empty /parents/ /
# What is mounted on these takes their owner and mode, and the server refuses others.
COPY --from=empty --chown=65532:65532 --chmod=700 /data/ /var/lib/
# A backup is written outside the data directory.
COPY --from=empty --chown=65532:65532 --chmod=700 /root/ /
# The licences of what the binary holds travel with it, when the build gave them (a release does:
# scripts/release/notices.sh). The pattern lets a build without the file go through.
COPY LICENSE target/image/${TARGETARCH}/THIRD-PARTY-NOTICES.tx[t] /
COPY --chmod=755 target/image/${TARGETARCH}/khairan-server /khairan-server

USER 65532:65532
VOLUME /var/lib/khairan-server
EXPOSE 8080
ENTRYPOINT ["/khairan-server"]
CMD ["serve", "--config", "/etc/khairan-server/config.toml"]
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --start-interval=1s \
    CMD ["/khairan-server", "health", "--config", "/etc/khairan-server/config.toml"]
