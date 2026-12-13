FROM fedora:44

# php-embedded provides libphp.so; php-devel provides the headers the shim
# compiles against. php-fpm is installed because the differential tests
# (Task 18) use it as a correctness oracle.
RUN dnf -y install \
        php-cli php-devel php-embedded php-opcache php-fpm \
        gcc make git curl-minimal procps-ng python3 \
    && dnf clean all

# Extensions real applications need. Symfony wants dom/mbstring/intl/pdo;
# WordPress wants mysqli and gd. These also make the warm-request model work
# harder: every extension is another place per-request module state can hide.
RUN dnf -y install \
        php-pdo php-mysqlnd php-mbstring php-xml php-intl php-gd \
        php-sodium php-bcmath php-process php-pecl-zip php-soap php-ftp \
        mariadb sqlite unzip \
        nginx httpd-tools \
    && dnf clean all

RUN curl -sS https://getcomposer.org/installer -o /tmp/composer-setup.php \
    && php /tmp/composer-setup.php --install-dir=/usr/local/bin --filename=composer \
    && rm /tmp/composer-setup.php

ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
      | sh -s -- -y --no-modify-path --default-toolchain 1.97.0

# The container runs as the host user so build artefacts are not root-owned.
# That user does not exist in the image, so the toolchain must be world-usable.
RUN chmod -R a+rwX /usr/local/cargo /usr/local/rustup

# Named volumes inherit ownership from the image directory they shadow, so
# these must exist and be writable before the volume is created.
RUN mkdir -p /usr/local/cargo/registry /work/target \
    && chmod -R 777 /usr/local/cargo/registry /work/target

WORKDIR /work
