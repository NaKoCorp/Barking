---
title: Aide
description: Réponses aux questions fréquentes et aux messages d'erreur de l'app Barking pour iPhone, et comment nous joindre ou signaler un problème.
---

**Besoin d'aide ?** Écrivez à [support@nakocorp.com](mailto:support@nakocorp.com). Précisez votre modèle d'iPhone, votre version d'iOS, et ce qu'affiche l'app.

> [!IMPORTANT]
> N'envoyez jamais votre phrase de récupération à qui que ce soit, pas même à nous. Nous ne vous la demanderons jamais : qui a vos 24 mots peut se faire passer pour vous.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Ne vous y fiez pas encore pour des communications sensibles. Voir [Limites](../start/limits.md).

## Obtenir l'app

### Barking est-il sur l'App Store ?

Pas encore. En attendant, l'app se compile depuis les sources sur un Mac avec Xcode : voir [Installer](../start/install.md#app-iphone). Elle nécessite un iPhone sous iOS 26.0 ou plus récent.

## Envoyer et recevoir

### Discussions affiche « Aucun relais joignable. »

Aucun relais n'a répondu lors de la dernière synchronisation. Vos messages attendent sur votre iPhone et partent quand un relais répond. Celui qu'aucun relais n'accepte sous 7 jours environ expire : voir [Non distribué](#mon-message-indique-non-distribué). Vérifiez votre connexion, puis ouvrez l'onglet Réseau et touchez **Synchroniser**. L'onglet peut dire si votre connexion ou les relais sont en cause : voir [Quand aucun relais ne répond](network.md#quand-aucun-relais-ne-répond).

### Discussions affiche « Synchro impossible pour l'instant. »

Quelque chose sur cet iPhone a arrêté la dernière synchronisation : les relais n'y sont pour rien. Vos messages attendent sur votre iPhone, et Barking réessaie seul tant que l'app est ouverte. Si le bandeau reste, fermez l'app puis rouvrez-la. Voir [Réseau](network.md).

### L'onglet Réseau affiche « Aucun relais »

L'app ne connaît aucun relais. Une version compilée peut arriver avec des relais déjà listés ; celle-ci n'en a pas. Ajoutez-en un à la main avec **Ajouter un relais**, ou ouvrez un lien de relais qu'on vous a partagé. Voir [Ajouter un relais](network.md#ajouter-un-relais).

### Mon message reste En attente

Il est scellé et enregistré sur votre iPhone, mais aucun relais ne l'a encore accepté. Même réponse que plus haut : vérifiez le réseau et touchez **Synchroniser**.

### Mon message indique Non distribué

Aucun appareil de votre contact ne l'a confirmé avant son expiration, environ 7 jours après l'envoi. Son téléphone est peut-être resté hors ligne, ou il n'utilise plus Barking. Si son détail indique qu'il n'a jamais quitté cet iPhone, aucun relais ne l'a accepté à temps : vérifiez l'onglet Réseau. Touchez **Réessayer** dans les actions du message pour l'envoyer à nouveau.

### Mon message indique En attente d'acceptation

Votre contact n'a pas encore accepté votre invitation. Vos messages lui arriveront dès qu'il l'aura fait. S'il ne l'a pas reçue, la conversation propose **Renvoyer**, une fois par jour.

### Je ne reçois pas de notifications

Ouvrez Réglages › Notifications.

- **Aucun relais de réveil dans cette version** : la version compilée de l'app n'a pas de relais de push, les notifications instantanées ne sont donc pas disponibles. Les messages arrivent quand vous ouvrez l'app.
- **Les notifications sont désactivées dans les Réglages de l'iPhone** : touchez **Ouvrir les Réglages de l'iPhone** et autorisez-les.
- Sinon, vérifiez que **Notifications instantanées** est activé.

Voir [Notifications](notifications.md).

## Contacts

### « Ce n'est pas une carte Barking »

Le code QR ou le lien que vous avez ouvert ne contient pas de carte de contact Barking. Demandez à votre contact d'afficher de nouveau **Mon code**, ou d'utiliser **Partager mon lien**.

### « Carte trop ancienne. Demande-en une nouvelle. »

La carte vient d'une version précédente de Barking, ou ses clés ont plus de 37 jours : les clés d'une carte changent chaque semaine, si bien qu'une carte vaut environ un mois. Demandez à votre contact d'afficher de nouveau **Mon code**, ou de renvoyer **Partager mon lien**.

### « C'est ta propre carte »

Vous avez scanné votre propre code. Scannez plutôt celui de votre contact.

### « Tu as bloqué cette personne »

Vous avez bloqué cette personne auparavant. Débloquez-la dans Réglages › Contacts bloqués, puis ajoutez-la de nouveau.

### « La caméra n'est pas disponible »

Barking n'a pas accès à la caméra. Autorisez-la dans les Réglages de l'iPhone, ou demandez son lien à votre contact.

### « Ta carte est trop grande pour une invitation »

Votre carte n'a pas pu partir en invitation. Ajoutez-vous en personne : touchez **Montrer mon code** et laissez votre contact le scanner.

### « Ce message nécessite une version plus récente de Barking »

Votre contact utilise une version plus récente de l'app. Installez une version plus récente de Barking pour lire ce message.

## Appareils et restauration

### Après une mise à jour, Barking repart du début

Cette version n'est pas compatible avec les données des versions précédentes : l'app les efface et démarre comme sur un nouvel iPhone. Restaurez votre identité avec vos 24 mots (voir [Restaurer sur un nouvel iPhone](recover.md)), puis demandez une nouvelle carte à vos contacts. Les relais et les contacts restés sur une version précédente ne peuvent pas vous joindre, ni vous les joindre.

### J'ai perdu mon iPhone

Si vous avez un autre appareil lié, retirez-en l'iPhone perdu (Réglages › Appareils liés › **Retirer**), puis liez le nouvel iPhone. Sinon, restaurez avec vos 24 mots : votre identité revient, votre historique de messages non. Voir [Restaurer sur un nouvel iPhone](recover.md).

### J'ai perdu ma phrase de récupération

Personne ne peut vous la rendre : ni Barking ni nous ne la gardons. Tant qu'il vous reste un appareil avec votre identité, continuez à vous en servir, et gardez au moins deux appareils liés. Sans la phrase et sans appareil, l'identité est perdue.

### « Ces 24 mots ne correspondent à aucune identité »

Un mot est faux ou mal placé. Comparez chaque mot avec votre copie. Un mot absent de la liste de mots est signalé.

### La liaison affiche « Cette offre a expiré » ou « Cette offre a déjà servi »

Un code de liaison est valable 10 minutes et ne sert qu'une fois. Touchez **Recommencer** sur les deux appareils.

### Appareils liés affiche « Seul ton appareil administrateur peut en lier de nouveaux »

Seul l'appareil administrateur peut en lier un nouveau. Partez de l'appareil étiqueté **admin** dans Réglages › Appareils liés.

### « Cet appareil a été retiré de ton compte »

Un autre de vos appareils a retiré celui-ci. Il peut encore lire, mais plus envoyer. Touchez **Réinitialiser cet appareil**, puis liez-le à nouveau depuis votre appareil administrateur.

## Sécurité et données

### « Définis d'abord un code sur l'iPhone »

Le verrou de l'app s'appuie sur le code de l'iPhone. Définissez-en un dans les Réglages de l'iPhone, puis activez **Verrouiller Barking**.

### « Barking n'a pas pu ouvrir tes données »

Si l'écran indique **Déverrouille le téléphone et réessaie**, vos données sont intactes : déverrouillez l'iPhone et touchez **Réessayer**. S'il indique que l'iPhone ne peut plus lire vos données, par exemple après la restauration d'une sauvegarde d'un autre iPhone, voir [Quand les anciennes données sont illisibles](recover.md#quand-les-anciennes-données-sont-illisibles).

### Sécurité affiche « Verrouillée : sa clé a disparu »

La clé qui verrouillait votre identité sur cet iPhone a disparu, par exemple après la suppression de son code. Touchez **La verrouiller à nouveau avec tes 24 mots**.

### Que voient les autres ?

Vos contacts voient votre nom, votre carte et vos messages. Les relais voient des paquets scellés, leur classe de taille, et l'adresse IP des clients qui s'y connectent : un relais qui garde la boîte aux lettres d'une conversation peut relier l'adresse qui dépose un paquet à celle qui vient le chercher. Un client continue de demander chaque boîte quotidienne pendant 10 jours. Si les notifications instantanées sont activées, le relais de push voit le jeton de push de votre iPhone et quand il est réveillé. Apple voit quand votre iPhone est réveillé. Si vous avez activé les médias dans Réglages › Médias, Klipy voit votre adresse IP, vos recherches, et les GIF, stickers, clips et mèmes que vous envoyez et affichez (voir [Sécurité](../security/index.md#gif-stickers-clips-et-mèmes-iphone-désactivés-par-défaut)). Voir [Limites](../start/limits.md), et Réglages › Transparence dans l'app.

## Signaler un problème

- **Un bug ou une question** : [support@nakocorp.com](mailto:support@nakocorp.com), ou une issue sur [GitHub](https://github.com/NaKoCorp/Barking/issues). Précisez votre modèle d'iPhone et votre version d'iOS, et n'incluez jamais votre phrase de récupération.
- **Une faille de sécurité** : signalez-la en privé, comme l'explique [Signaler une faille](../security/report.md).

Voir aussi la [politique de confidentialité](https://www.nakocorp.com/fr/confidentialite/).
