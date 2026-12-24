{
  lib,
  dockerTools,
  cacert,
  sunday-slate,
}:

let
  uid = "1000";
  server = lib.getExe sunday-slate;
  seconds = n: n * 1000000000;
in
dockerTools.buildLayeredImage {
  name = "sunday-slate";
  # Local loads get a stable name for the docs; releases push version tags.
  tag = "latest";

  # Puts sunday-slate on PATH so `docker exec` can run its commands by name.
  contents = [ cacert sunday-slate ];

  # The storage directory is created owned by the server user so a fresh named
  # volume inherits it; /tmp is for SQLite temporary files.
  fakeRootCommands = ''
    mkdir -p etc/sunday-slate data tmp
    chown ${uid}:${uid} data
    chmod 0700 data
    chmod 1777 tmp
    echo 'sunday-slate:x:${uid}:${uid}::/data:/sbin/nologin' > etc/passwd
    echo 'sunday-slate:x:${uid}:' > etc/group
  '';

  config = {
    Entrypoint = [ server ];
    User = "${uid}:${uid}";
    # config.toml is read from the working directory.
    WorkingDir = "/etc/sunday-slate";
    Env = [
      "SUNDAY_SLATE_BIND_ADDR=0.0.0.0:3000"
      "SUNDAY_SLATE_STORAGE_DIR=/data"
      "SSL_CERT_FILE=${cacert}/etc/ssl/certs/ca-bundle.crt"
    ];
    ExposedPorts."3000/tcp" = { };
    Volumes."/data" = { };
    Healthcheck = {
      Test = [ "CMD" server "healthcheck" ];
      Interval = seconds 30;
      Timeout = seconds 10;
      StartPeriod = seconds 30;
      StartInterval = seconds 5;
      Retries = 3;
    };
    Labels = {
      "org.opencontainers.image.title" = "Sunday Slate";
      "org.opencontainers.image.description" = sunday-slate.meta.description;
      "org.opencontainers.image.source" = sunday-slate.meta.homepage;
      "org.opencontainers.image.licenses" = sunday-slate.meta.license.spdxId;
      "org.opencontainers.image.version" = sunday-slate.version;
    };
  };
}
