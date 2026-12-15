FROM --platform=$BUILDPLATFORM python:3.12-slim AS certificates
FROM scratch
ARG TARGETARCH
ARG VERSION
LABEL org.opencontainers.image.title="kramecs" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.source="https://github.com/KRAM-PRO/hemcs" \
      org.opencontainers.image.description="Manage Amazon ECS Fargate releases with YAML and Jinja"
COPY --from=certificates /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --chmod=0555 ${TARGETARCH}/kramecs /usr/local/bin/kramecs
ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt HOME=/tmp
WORKDIR /work
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/kramecs"]
CMD ["--help"]
