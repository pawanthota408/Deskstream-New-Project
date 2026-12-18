# System Architecture

## Overview
The system is structured as a modular monorepo:
- **Desktop Client (`apps/desktop`)**: Tauri v2 + React + TypeScript frontend + Rust native backend.
- **Signaling Server (`servers/signaling`)**: Node.js + TypeScript WebSocket signaling and health-check service.
- **Shared Packages (`packages/*`)**: Versioned protocol contracts (`protocol`), domain types (`shared-types`), and validation (`validation`).
- **Infrastructure (`infrastructure/*`)**: Docker Compose for PostgreSQL and Redis, plus Coturn STUN/TURN configuration.

## Separation of Concerns
- UI components remain decoupled from business logic via typed service interfaces (`src/services/`).
- Platform-specific native APIs are isolated in `src-tauri/src/platform/`.
- Signaling server handles only session discovery, approval, and SDP/ICE exchange—never primary media transport.
