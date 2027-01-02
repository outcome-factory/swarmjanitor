---
kind: fix
title: Drive the gone-job-app rule in the live-rules check
sentence: The daily live-rules check drives programs of a finished board run.
no-note: internal check reading in the results file
---

The daily `live-rules` check gets a driver for `gone-job-app`: a program that runs from the folder of a finished board run must be handed to the act, and one that runs from a live run's folder must not. Twenty of the 32 rules have a driver now; the others write ok false with that reason.
