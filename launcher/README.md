# Sench MP Launcher

Лаунчер для Windows. [Последние сборки](https://github.com/senchsus/SenchMP/actions/workflows/sench-world.yml) и [инструкция по настройке](../SenchMP/README.md).

Распакуйте оба архива одного запуска в одну папку. Лаунчер ищет `senchmp.dll` в `mods`, а `senchmp-server.exe` в `server`. Можно положить оба файла рядом с `SenchMP-Launcher.exe`.

| Раздел | Что делать |
|---|---|
| Host | Включите Private co-op и выберите Duo или Trio. Задайте пароль и адрес локальной сети или VPN. |
| Join | Укажите адрес ведущего, порт, ник и пароль. Для продолжения оставьте Keep my current save. |
| Saves | Проверьте слоты, создайте резервную копию или откройте старую папку сохранений через добавление папки. |
| Sessions | Посмотрите журнал запуска. Не публикуйте его без проверки личных данных. |

Слоты лаунчера хранятся в `%APPDATA%\Sench MP\slots`. Старые библиотеки автоматически не переносятся. Перед изменениями закройте игру. Файл конфигурации сервера содержит пароль.

Для сборки запустите `cargo test --locked --manifest-path launcher/Cargo.toml`, затем `cargo build --locked --release --manifest-path launcher/Cargo.toml`. Готовый файл находится в `launcher/target/release/senchmp-launcher.exe`.
