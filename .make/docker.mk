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

.PHONY: docker.create.envfile
docker.create.envfile: ## Create a docker environment file
	if [ ! -f .env.docker ]; then cp .env.example .env.docker; fi

.PHONY: docker.build
docker.build: ## Build Docker image, DOCKER_FILE and DOCKER_IMAGE_TAG are optional e.g make docker.build DOCKER_FILE=Dockerfile DOCKER_IMAGE_TAG=dev
	@echo "${GREEN} Building Docker image"
	docker build -f $(DOCKER_FILE) . -t $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)
	@echo "${GREEN} Done building Docker image"

.PHONY: docker.run
docker.run: docker.create.envfile ## Run the Docker container e.g make docker.run
	@if ! docker image inspect $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) >/dev/null 2>&1; then \
		echo "${GREEN} Building Docker Image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG)"; \
		docker build -f $(DOCKER_FILE) . -t $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
		echo "${GREEN} Done building docker Image $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG), running container"; \
		docker run --env-file .env.docker -t $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
	else \
		echo "${GREEN} Running docker image on $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG) on host port $(DOCKER_HOST_PORT)"; \
		docker run --env-file .env.docker -p $(DOCKER_HOST_PORT):$(DOCKER_PORT) --name=$(DOCKER_IMAGE) -t $(DOCKER_IMAGE):$(DOCKER_IMAGE_TAG); \
	fi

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

PROFILES ?= database,broker,cache
.PHONY: docker.up
docker.up: docker.create.envfile ## Start Docker services in specified profiles e.g. make docker.up PROFILES=database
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

.PHONY: docker.down
docker.down: ## Stops the Docker services running e.g. make docker.down
	@echo "${GREEN} Shutting down docker services"
	docker compose down

.PHONY: docker.reset
docker.reset: confirm ## Stops the Docker services running and deletes the data volumes attached e.g make docker.reset
	@echo "${GREEN} Shutting down docker services and deleting volumes attached"
	docker compose down -v
