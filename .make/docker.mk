####################################################
## Docker image commands
## (the local database lives in database.mk)
####################################################

IMAGE ?= events-service
IMAGE_TAG ?= local

.PHONY: docker.build
docker.build: ## Builds the Docker image locally, e.g. make docker.build IMAGE_TAG=dev
	docker build -t $(IMAGE):$(IMAGE_TAG) .

.PHONY: docker.run
docker.run: ## Runs the image built by docker.build, e.g. make docker.run
	docker run --rm -p $${SERVER_PORT:-8080}:8080 $(IMAGE):$(IMAGE_TAG)
