ROOT_DIR:=$(shell dirname $(realpath $(lastword $(MAKEFILE_LIST))))

include $(ROOT_DIR)/.make/common.mk

include $(ROOT_DIR)/.make/dev.mk

include $(ROOT_DIR)/.make/test.mk

include $(ROOT_DIR)/.make/docker.mk

include $(ROOT_DIR)/.make/tools.mk

include $(ROOT_DIR)/.make/database.mk

include $(ROOT_DIR)/.make/ci.mk

include $(ROOT_DIR)/.make/diagrams.mk
