# Single entry point. Works on Linux, macOS, and Windows (Git Bash or WSL) with Docker installed.
COMPOSE ?= docker compose

.PHONY: help up down logs test verify ps reset

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-8s %s\n", $$1, $$2}'

up: ## Build and start app, database, and simulator (app on http://localhost:8080)
	$(COMPOSE) up -d --build

down: ## Stop everything; the database volume (your data) is kept
	$(COMPOSE) down

logs: ## Follow app and simulator logs
	$(COMPOSE) logs -f app simulator

ps: ## Show service status
	$(COMPOSE) ps

test: ## Unit + integration tests (Rust, against the compose PostgreSQL)
	$(COMPOSE) --profile test run --rm test

verify: ## Bring the stack up, post a failure scenario, compare results with the expected answers
	./scripts/verify.sh

reset: ## DANGER: stop everything AND delete the database volume
	$(COMPOSE) --profile test down -v
