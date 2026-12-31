# Инфраструктура

- `compose.yaml` в корне запускает PostgreSQL с постоянным томом и API на loopback. Порт базы не публикуется.
- `compose.lan.yaml` добавляет Nginx с доверенным HTTPS в том же проекте. Публикуется только HTTPS, без прямого доступа к API и БД. См. [настройку LAN](../docs/DEVELOPMENT.md#attended-lan-acceptance).
- `network/compose.yaml` предназначен только для изолированной проверки в CI. Coturn и Pion используют внутреннюю сеть, временный секрет и временный CA, без открытых портов на хосте. См. [описание сетевых тестов](../docs/NETWORK.md#что-проверяют-автоматические-тесты).

Для VPS используется отдельный [production/compose.yaml](production/compose.yaml) из Linux-архива. См. [порядок установки](../docs/DEPLOYMENT.md#docker-vps). Конфигурации разработки и сетевой лаборатории публиковать нельзя.
