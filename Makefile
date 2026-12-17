PORT ?= 8000

.PHONY: landing
landing:
	python3 -m http.server --bind 127.0.0.1 --directory docs "$(PORT)"
