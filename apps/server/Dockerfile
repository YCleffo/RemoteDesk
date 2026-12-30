FROM golang:1.25-bookworm@sha256:3b4a11519ad929d1e1d261a12cff056f0c85b735253d7d861346b9c6f8b36437 AS source
WORKDIR /src
COPY go.mod go.sum ./
RUN for attempt in 1 2 3; do go mod download && exit 0; sleep 2; done; exit 1
COPY . .

FROM source AS checks
RUN --mount=type=cache,id=remotedesk-go-build,target=/root/.cache/go-build,sharing=locked \
    test -z "$(gofmt -l cmd internal)" && go mod verify && go vet ./... && go test -race -count=1 -v ./... && go build ./cmd/server


FROM source AS server-build
RUN --mount=type=cache,id=remotedesk-go-build,target=/root/.cache/go-build,sharing=locked \
    CGO_ENABLED=0 go build -mod=readonly -trimpath -o /out/server ./cmd/server

FROM source AS probe-build
RUN --mount=type=cache,id=remotedesk-go-build,target=/root/.cache/go-build,sharing=locked \
    CGO_ENABLED=0 go build -mod=readonly -trimpath -o /out/netprobe ./cmd/netprobe

FROM scratch AS netprobe
COPY --from=probe-build /out/netprobe /netprobe
USER 65532:65532
ENTRYPOINT ["/netprobe"]

FROM scratch AS server
COPY --from=server-build /out/server /server
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/server"]
