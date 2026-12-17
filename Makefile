PORT ?= 8000

.PHONY: landing
landing:
	./tools/landing "$(PORT)"
