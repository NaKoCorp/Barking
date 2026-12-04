---
title: Appareils
description: Lier un deuxième appareil à votre identité en ligne de commande, en échangeant quatre fichiers, avec l'historique des messages si vous le souhaitez.
---

Une identité peut compter jusqu'à huit appareils. Un nouvel appareil la rejoint en échangeant quatre fichiers avec l'appareil qui détient votre clé racine : une offre, une demande, un lot de liaison et, si vous le voulez, l'historique. Les appareils se tiennent ensuite à jour : messages envoyés, contacts, liste des appareils.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

<!-- figure: link-device -->

## Qui fait quoi

- **L'appareil administrateur** détient la clé racine : c'est celui où vous avez lancé `init` ou `recover`. Lui seul peut proposer et accepter une liaison. Sur un autre appareil, `link offer` s'arrête avec `This device does not hold the root key`.
- **Le nouvel appareil** n'a pas encore d'identité. `link request` crée son répertoire de données.

Dans les exemples, l'appareil administrateur utilise le répertoire par défaut et le nouvel appareil `--home ~/.barking-desktop` ; en pratique, ce sont le plus souvent deux machines.

## Lier un appareil

1. **Écrivez une offre sur l'appareil administrateur.**

   ```sh
   barking link offer --out offer.bin
   ```

   ```text
   Link offer written: offer.bin
   It is valid for 10 minutes and can be used only once.
   Hand this file to the new device over a channel you control.
   ```

   L'offre contient un secret qui protège la suite de l'échange ; il n'est jamais affiché. Une nouvelle offre remplace la précédente.

2. **Écrivez une demande sur le nouvel appareil.** Donnez un nom à l'appareil et une phrase de passe (demandée deux fois) :

   ```sh
   barking --home ~/.barking-desktop link request --offer offer.bin --name desktop --out request.bin
   ```

   ```text
   Link request written: request.bin
   Hand it to the admin device (`barking link accept`).
   Delete the offer file now: offer.bin
   ```

   Tant que la liaison n'est pas finalisée, le nouvel appareil refuse les commandes qui exigent un appareil lié, avec ``This device is waiting for its link to finish: run `barking link finish` ``.

3. **Acceptez sur l'appareil administrateur.** `--history` écrit en plus votre historique de messages, chiffré ; `--packets` écrit les paquets qui annoncent la nouvelle liste d'appareils à vos contacts et à vos appareils :

   ```sh
   barking link accept --request request.bin --out bundle.bin --history history.bin --packets outgoing
   ```

   ```text
   Device linked: desktop
   Link bundle written: bundle.bin
   History written: history.bin
   outgoing/f7bcdd1303753b4a7b383d8dcafc4ebc.pkt
   ```

   Sans `--packets`, ces paquets attendent dans la file d'envoi : `barking sync` les dépose, ou `barking outbox --out <dossier>` les écrit. Vos contacts voient alors `<vous> updated their device list`, et écrivent aussi au nouvel appareil.

   L'offre est consommée à cette étape. Accepter de nouveau la même demande, ou accepter après les 10 minutes, échoue avec `Link rejected: offer missing or already used` : écrivez une nouvelle offre.

4. **Finalisez sur le nouvel appareil.**

   ```sh
   barking --home ~/.barking-desktop link finish --bundle bundle.bin --history history.bin
   ```

   ```text
   Link completed.
   Fingerprint: 75pp-2dvr-a4w3-ufmd-6jvy-tviv-l63n-lhrd-aniw-h6hz-35kr-3f3l-444q
   Delete the link files now: the offer, the link bundle and the history. They are no longer needed, and the bundle and the history contain your contacts and your messages.
   ```

   L'empreinte est celle de votre identité. Le nouvel appareil a désormais vos contacts et, avec `--history`, vos messages. La finalisation est refusée plus d'un jour après l'expiration de l'offre : recommencez alors avec une nouvelle offre.

5. **Supprimez les fichiers.** Effacez `offer.bin`, `request.bin`, `bundle.bin` et `history.bin` sur les deux machines.

## Transporter les fichiers sans risque

Le lot de liaison et l'historique sont chiffrés avec une clé dérivée du secret de l'offre, et signés par votre clé racine. Quelqu'un qui mettrait la main sur l'offre et le lot pourrait lire vos contacts et, avec le fichier d'historique, vos messages. Il ne pourrait pas les falsifier : la signature ne correspondrait plus.

Faites donc passer les fichiers par un canal que vous maîtrisez : une clé USB, un câble direct, un partage sur votre réseau local. Évitez l'e-mail et les dossiers dans le cloud. Les fichiers sont écrits avec les droits `0600`, lisibles par votre seul utilisateur.

## Limites

- **Huit appareils** par identité. La liaison d'un neuvième appareil est refusée (pour l'instant avec un message trompeur, `Text too long`).
- **Un seul appareil administrateur.** Le client en ligne de commande n'a pas de commande pour retirer un appareil lié ni pour transférer la clé racine à un autre appareil.
- **L'historique est un instantané.** Il contient les messages présents au moment de `link accept`. Après la liaison, les nouveaux messages arrivent sur tous les appareils.

Pour lier un iPhone à votre identité, ou gérer vos appareils depuis l'app, voir [Les appareils dans l'app](../app/devices.md).

## Pour la suite

- [Référence](reference.md#barking-link-offer) pour toutes les options des quatre commandes.
- [Messages](messages.md#synchroniser-avec-les-relais), pour envoyer la mise à jour de la liste d'appareils par les relais.
