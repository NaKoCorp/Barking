---
title: App iPhone
description: Ce que fait l'app Barking pour iPhone, ce qu'il lui faut, comment l'installer et où chaque tâche est expliquée.
---

L'app Barking est une messagerie chiffrée de bout en bout pour iPhone, sans numéro de téléphone ni serveur central. Elle garde votre identité, vos contacts et vos conversations, et fait circuler des paquets scellés par des nœuds relais, comme le [client en ligne de commande](../cli/index.md).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Ne vous y fiez pas encore pour des communications sensibles. Voir [Limites](../start/limits.md).

![L'onglet Discussions : l'entrée Invitations et deux demandes de contact, sous le bandeau Aucun relais joignable](../../assets/screens/fr/chats-light.png)

## Ce qu'il vous faut

- **Un iPhone sous iOS 26.0 ou plus récent.** L'app ne fonctionne que sur iPhone.
- **Une version compilée de l'app.** Elle n'est pas encore sur l'App Store. En attendant, vous la compilez depuis les sources sur un Mac avec Xcode : voir [Installer](../start/install.md#app-iphone) et [Développer : l'application iOS](../contribute/develop.md#application-ios).
- **Au moins un relais.** Une version compilée peut arriver avec des relais déjà listés. Sinon, ajoutez-en un dans l'onglet Réseau : voir [Réseau](network.md).

## Comment l'app est organisée

L'app compte quatre onglets :

- **Discussions** : vos conversations, les demandes de contact reçues, et **Nouveau message**.
- **Contacts** : les personnes que vous avez ajoutées, et **Ajouter un contact**.
- **Réseau** : si un relais répond, ce qui attend de partir, **Synchroniser**, et les relais qu'utilise l'app.
- **Réglages** : appareils liés, identité, notifications, sauvegarde des contacts, sécurité, contacts bloqués, transparence et apparence de l'app.

Les mots employés ici (identité, carte de contact, boîte aux lettres, paquet, relais, code de sécurité) sont définis une fois pour toutes dans [Concepts](../start/concepts.md).

L'app vous tutoie ; ces pages citent ses boutons tels qu'elle les affiche.

## Pages de cette section

| Page | Contenu |
|---|---|
| [Premiers pas](get-started.md) | Créer votre identité et garder votre phrase de récupération. |
| [Contacts](contacts.md) | Ajouter quelqu'un en personne ou par lien, invitations et demandes. |
| [Vérifier un contact](verify.md) | Comparer le code de sécurité. |
| [Messages](messages.md) | Écrire, répondre, réagir, messages éphémères, états d'acheminement. |
| [Appareils](devices.md) | Lier un autre iPhone, l'appareil administrateur, retirer un appareil. |
| [Notifications](notifications.md) | Réveils immédiats, aperçus, et qui voit quoi. |
| [Réseau](network.md) | L'onglet Réseau, les relais, les paquets en attente. |
| [Réglages](settings.md) | Votre identité, la sauvegarde des contacts, le verrou, l'effacement, la transparence. |
| [Restaurer sur un nouvel iPhone](recover.md) | Retrouver votre identité avec vos 24 mots. |
| [Aide](help.md) | Questions fréquentes, messages d'erreur, et comment nous joindre. |
