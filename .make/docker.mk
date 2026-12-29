####################################################
## Docker image commands
## (the local database lives in database.mk)
####################################################

# make arguments that are defaulted
DOCKER_FILE ?= Dockerfile
DOCKER_IMAGE ?= jarida-service
DOCKER_IMAGE_TAG ?= local
DOCKER_PORT ?= 8900
DOCKER_HOST_PORT ?= 8900
# The network compose.yaml creates.
DOCKER_NETWORK ?= jarida_default

.PHONY: docker.build
docker.build: ## Build Docker image, DOCKER_FILE and DOCKER_IMAGE_TAG are optional e.g make docker.build DOCKER_FILE=Dockerfile DOCKER_IMAGE_TAG=dev
	@echo "${GREEN} Building Docker image"
	docker build -f $(DOCKER_FILE) . -t $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)
	@echo "${GREEN} Done building Docker image"

.PHONY: docker.run
# Joins the compose network, where configuration/docker.yaml finds Postgres and Ministack by name.
docker.run: ## Runs the server in a container against the local Postgres, building the image if it is missing. Needs `docker compose up -d postgres` and the migrations first, e.g. make docker.run DOCKER_HOST_PORT=8901
	@if ! docker image inspect $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) >/dev/null 2>&1; then \
		$(MAKE) docker.build; \
	fi
	docker run --rm -t --name=$(DOCKER_IMAGE) --network $(DOCKER_NETWORK) -e APP_ENVIRONMENT=docker \
		-e APP_APPLICATION__BASE_URL=http://127.0.0.1:$(DOCKER_HOST_PORT) \
		-p $(DOCKER_HOST_PORT):$(DOCKER_PORT) $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)

# See local hadolint install instructions: https://github.com/hadolint/hadolint
.PHONY: docker.lint
docker.lint: ## Lints the Dockerfile
	@echo "${GREEN} Running lint checks on Dockerfile"
	docker run --rm -i -v hadolint.yaml:/.config/hadolint.yaml hadolint/hadolint < $(DOCKER_FILE)
	@echo "Done linting Dockerfile"

# Reference: https://trivy.dev/latest/getting-started/
.PHONY: docker.scan
docker.scan: ## Scans a docker image for vulnerabilities, but first it will build the image
	@if ! docker image inspect $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) >/dev/null 2>&1; then \
		echo ">>>${GREEN} Building Docker image '$(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)' as it does not exist locally <<<<"; \
		docker build -f $(DOCKER_FILE) . -t $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
		echo ">>>${GREEN} Done building Docker image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG), scanning for vulnerabilities <<<<"; \
		docker run -v /var/run/docker.sock:/var/run/docker.sock -v ~/Library/Caches:/root/.cache/ aquasec/trivy image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
	else \
		echo ">>>${GREEN} Scanning Docker $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) image for vulnerabilities <<<<"; \
		docker run -v /var/run/docker.sock:/var/run/docker.sock -v ~/Library/Caches:/root/.cache/ aquasec/trivy image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
		echo "\n ${GREEN}>>> Done scanning docker image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) for vulnerabilities"; \
	fi

.PHONY: docker.push
docker.push: ## Pushes Docker image if it exists, otherwise it builds it, e.g 'make docker.push DOCKER_IMAGE=jarida DOCKER_IMAGE_TAG=local', the DOCKER_IMAGE and DOCKER_IMAGE_TAG are optional
	@if ! docker image inspect $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) >/dev/null 2>&1; then \
		echo "${GREEN} Docker Image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) does not exist, building..."; \
		docker build -f $(DOCKER_FILE) . -t $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
		echo "${GREEN} Done building docker Image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG), pushing image"; \
		echo "${GREEN} Pushing Docker image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)"; \
		docker push $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
		echo "${GREEN} Done pushing docker image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)"; \
	else \
		echo "${GREEN} Pushing Docker image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)"; \
		docker push $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
		echo "${GREEN} Done pushing docker image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)"; \
	fi

# Ref: https://github.com/slimtoolkit/slim
.PHONY: docker.slim.xray
docker.slim.xray: ## Runs an xray command using slim on the docker image, usage: 'make docker.slim.xray DOCKER_IMAGE_TAG=jarida-svc DOCKER_IMAGE_TAG=local', the DOCKER_IMAGE and DOCKER_IMAGE_TAG are optional
	@if ! docker image inspect $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) >/dev/null 2>&1; then \
		echo ">>>${GREEN} Building Docker image '$(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)' as it does not exist locally <<<<"; \
		docker build -f $(DOCKER_FILE) . -t $(DOCKER_IMAGE_TAG); \

		echo ">>>${GREEN} Done building Docker image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG), running Xray <<<<"; \

		docker run -it --rm -v /var/run/docker.sock:/var/run/docker.sock dslim/slim xray $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
	else \
		echo ">>>${GREEN} Running Xray Docker image '$(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)' <<<<"; \
		docker run -it --rm -v /var/run/docker.sock:/var/run/docker.sock dslim/slim xray $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
	fi

PROFILES ?= database,storage
.PHONY: docker.up
docker.up: ## Start Docker services in specified profiles e.g. make docker.up PROFILES=database
	@echo "${GREEN} Building and starting docker services in profiles $(PROFILES)"
	COMPOSE_PROFILES=$(PROFILES) docker compose up --build

.PHONY: docker.up.d
docker.up.d: ## Start Docker services in detached mode in specified profiles e.g. make docker.up.d PROFILES=database
	@echo "${GREEN} Building and starting docker services in detach mode"
	COMPOSE_PROFILES=$(PROFILES) docker compose up -d --build

.PHONY: docker.up.dry
docker.up.dry: ## Start Docker services in dry run mode in specified profiles e.g. make docker.up.dry PROFILES=database
	@echo "${GREEN} Building and starting docker services in detach mode"
	COMPOSE_PROFILES=$(PROFILES) docker compose up --dry-run

# Every service is in a profile, and `docker compose down` skips the profiles it is not given.
.PHONY: docker.down
docker.down: ## Stops the Docker services running e.g. make docker.down
	@echo "${GREEN} Shutting down docker services"
	docker compose --profile '*' down

.PHONY: docker.reset
docker.reset: confirm ## Stops the Docker services running and deletes the data volumes attached e.g make docker.reset
	@echo "${GREEN} Shutting down docker services and deleting volumes attached"
	docker compose --profile '*' down -v
