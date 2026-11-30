# Canic runtime changelog

## [0.289.0] - 2026-11-30

### 📦 Suppliers

Both workspaces select IC DB 0.43.1 and IC Jobs 0.40.0. Relay qualification uses the 0.2.2 registry library and matching counter fixture. IC DB changed its stored format. To keep existing rows, export them with the previous executable and import them into a fresh store. Applications that persist Jobs checkpoints must migrate their saved records and retain the new eight-byte format identifier for restore.
