---
title: Messages
description: Écrire, répondre, réagir, envoyer des GIF et des messages éphémères dans l'app iPhone, lire les états d'acheminement, réessayer et supprimer un message.
---

Un message que vous envoyez est scellé sur votre iPhone, déposé sur des relais, puis relevé par les appareils de votre contact, qui renvoient chacun un accusé de réception. L'app montre où en est chaque message sur ce trajet.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Écrire un message

Ouvrez une conversation depuis Discussions, ou touchez **Nouveau message** et choisissez un contact. Écrivez dans le champ **Message** et touchez **Envoyer**. Un message contient au plus 4 000 octets de texte ; un compteur apparaît quand vous approchez de la limite.

Ce que vous écrivez est chiffré de bout en bout : seuls les appareils de votre contact et les vôtres peuvent le lire. Tant que l'app est ouverte, elle se synchronise toutes les 15 secondes quand une conversation est ouverte, et toutes les 60 secondes sinon.

Maintenez le doigt sur un message pour ses actions :

- **Répondre** le cite au-dessus de votre prochain message. Sur une réponse, **Afficher l'original** ramène au message cité.
- **Réagir** ajoute un emoji ; vous pouvez en mettre 20 au plus sur un même message.
- **Copier** copie le texte.
- **Détails** ouvre l'acheminement du message (voir plus bas).
- **Supprimer** le retire (voir plus bas).

## Envoyer un GIF, un sticker, un clip ou un mème

Le visage souriant dans le champ (VoiceOver lit **GIF et stickers**) ouvre la feuille des médias : des onglets **GIF**, **Stickers**, **Clips** et **Mèmes**, et un seul champ de recherche. Touchez un élément pour le voir en grand avec son titre et ses tags, puis touchez **Envoyer**. Tant que les médias sont désactivés, l'onglet affiche à la place l'avertissement de Klipy, avec **Pas maintenant** et **Utiliser Klipy**. Un build sans clé Klipy affiche **Les GIF ne sont pas disponibles dans cette version**.

Le message ne porte que l'identifiant Klipy de l'élément, chiffré comme du texte. Le téléphone de votre contact charge l'élément depuis Klipy s'il a activé les médias ; sinon il affiche **GIF · de Klipy, désactivés**, et le toucher ouvre l'avertissement. Klipy voit votre adresse IP et ce que vous envoyez et affichez : voir [Sécurité](../security/index.md#gif-stickers-clips-et-mèmes-iphone-désactivés-par-défaut) et [Réglages](settings.md#médias).

## Messages éphémères

Le sablier à côté du champ fixe un délai pour les messages suivants : **Aucun délai**, 5 minutes, 1 heure, 1 jour, 1 semaine, ou **Personnalisé…** (de 1 minute à 7 jours). Un message éphémère s'efface de vos appareils ce délai après l'envoi, et des appareils de votre contact ce délai après lecture. Le champ l'indique avant l'envoi.

Votre contact peut toujours faire une capture d'écran. Une notification n'affiche jamais le texte d'un message éphémère.

## États d'acheminement

Chaque message envoyé affiche un état :

| État | Signification |
|---|---|
| **En attente** | Scellé et enregistré sur votre iPhone, en attente d'un relais. |
| **Sur le réseau** | Déposé sur des relais. Il y attend que les appareils de votre contact viennent le chercher. |
| **En attente d'acceptation** | Sur le réseau, mais votre contact n'a pas encore accepté votre invitation. |
| **Reçu** | Un appareil de votre contact l'a confirmé (deux coches). |
| **Non distribué** | Aucune confirmation n'est revenue avant l'expiration du message, environ 7 jours après qu'il a été scellé. |
| **Secours préparé** | Aucun appareil de votre contact ne l'a confirmé. Une copie de secours, qu'il pourra lire même sur un nouveau téléphone, attend un relais ou est partie. Elle expire environ 7 jours après sa préparation. Si elle était partie et qu'aucune confirmation n'est revenue, l'app interroge les relais qui la gardaient : une fois qu'ils confirment ne plus l'avoir, le message quitte cet état, le plus souvent pour **Non distribué**, qui propose **Réessayer**. S'ils ne peuvent pas tous être vérifiés dans la journée qui suit l'expiration, il reste dans cet état. |

**Détails** montre chaque étape avec son heure : scellé sur cet iPhone, déposé sur tel relais, reçu sur tel appareil de votre contact. Sous un relais, **A pu voir** dit ce que ce relais a pu apprendre : un paquet scellé pour une boîte aux lettres qui change chaque jour, sa taille, et l'adresse IP de qui l'a déposé. Ni l'expéditeur, ni le texte.

Au-dessus des étapes, un petit dessin montre le trajet : votre iPhone, les relais qui ont pris le message, trois au plus, et votre contact. Il ne montre que ce que votre iPhone a enregistré. Quand un accusé de réception est arrivé, une ligne dit que votre iPhone ne sait pas auprès de quel relais il a été récupéré. Aux plus grandes tailles de texte, le dessin laisse la place aux étapes.

![Le détail d'un message non distribué : le dessin de son trajet, les étapes de l'acheminement, la raison, Réessayer et les appareils du contact](../../assets/screens/fr/message-not-delivered-light.png)

Un message non distribué propose **Réessayer**, dans ses actions et dans son détail. Pour voir tout ce qui attend de partir, ouvrez l'onglet Réseau : voir [Réseau](network.md#en-attente).

## Supprimer un message

**Supprimer** demande d'abord confirmation, et dit ce qui va se passer selon l'endroit où se trouve le message :

- **En attente** : il n'a pas quitté cet iPhone ; votre contact ne le recevra pas. Le bouton s'appelle **Supprimer et annuler**.
- **Sur le réseau** : votre contact le recevra quand même.
- **Reçu** : votre contact garde sa copie.

La suppression s'applique à tous vos appareils liés. Elle n'efface jamais la copie qui se trouve sur les appareils de votre contact.

Pour supprimer toute une conversation, faites-la glisser dans Discussions. Les messages sont effacés sur tous vos appareils, et la personne reste dans vos contacts.

## Pour la suite

- [Notifications](notifications.md) : être prévenu quand un message arrive.
- [Réseau](network.md) : les relais et les paquets en attente.
