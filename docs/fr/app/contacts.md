---
title: Contacts
description: Ajouter quelqu'un dans l'app iPhone en personne ou par lien, envoyer une invitation, répondre aux demandes, renommer, bloquer ou supprimer un contact.
---

Barking n'a ni annuaire ni numéros de téléphone. Vous ajoutez des personnes que vous connaissez, à partir de leur code ou d'un lien reçu par un canal de confiance. Chaque contact est une carte de contact : son nom, ses clés publiques et ses appareils (voir [Concepts](../start/concepts.md#carte-de-contact)).

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe, et les relais voient l'adresse IP des clients qui s'y connectent. Voir [Limites](../start/limits.md).

## Ajouter quelqu'un en personne

1. **Ouvrez Ajouter un contact.** Dans l'onglet Contacts, touchez **Ajouter un contact**. Dans Discussions, **Nouveau message** le propose aussi.
2. **L'un montre son code, l'autre le scanne.** La feuille a deux onglets : **Scanner** ouvre la caméra, **Mon code** affiche votre code QR. **Afficher en grand** l'agrandit.
3. **Vérifiez qui vous ajoutez.** L'app affiche le nom et l'empreinte lus sur la carte. Vous pouvez saisir un **Alias (facultatif)** : le nom sous lequel vous voyez ce contact, à la place de celui qu'il a choisi.
4. **Touchez Ajouter.** L'app ouvre ensuite le code de sécurité du contact. Comparez-le tout de suite, ou touchez **Plus tard** : voir [Vérifier un contact](verify.md).

![L'ajout de Sam : le nom, l'empreinte, un champ d'alias et l'interrupteur Envoyer une invitation](../../assets/screens/fr/add-contact-light.png)

## Ajouter quelqu'un à distance

Dans **Mon code**, **Partager mon lien** partage un lien `barking://card#…` qui contient votre carte. Envoyez-le par un canal de confiance. Quand votre contact l'ouvre sur un iPhone équipé de Barking, l'écran d'ajout s'ouvre avec votre carte, comme s'il avait scanné votre code.

Une carte vaut environ un mois : ses clés changent chaque semaine, et au-delà de 37 jours l'app la refuse avec **Carte trop ancienne. Demande-en une nouvelle.** Envoyez un lien récent plutôt qu'un ancien. Une carte ne contient aucun secret : elle permet de vous écrire, pas de lire vos messages. Mais un lien reçu par un canal douteux pourrait contenir la carte de quelqu'un d'autre. C'est pour cela que vous comparez ensuite le code de sécurité.

## Invitations

**Envoyer une invitation** est activé par défaut à chaque ajout. Votre carte part alors, chiffrée, vers les appareils de l'autre personne, et vous apparaissez dans ses Discussions comme une demande de contact. Sans invitation, elle ne voit vos messages qu'après vous avoir ajouté.

Sur la page du contact, la section **Invitation** indique où elle en est : **Invitation envoyée**, **Sans réponse**, **Acceptée** ou **Aucune invitation envoyée**. Vous pouvez la renvoyer une fois par jour : avant cela, le bouton affiche **Possible dans** et le nombre d'heures restantes. Selon l'état, le bouton s'appelle **Envoyer une invitation**, **Renvoyer l'invitation** ou **Inviter à nouveau** ; si la personne vous a supprimé de ses contacts, une nouvelle invitation lui permet de vous rajouter.

Si votre carte est trop grande pour partir en invitation, ou si l'invitation n'a pas pu partir, l'app vous le dit et propose **Montrer mon code** : ajoutez-vous plutôt en personne.

## Répondre à une demande de contact

Une demande apparaît dans Discussions avec l'étiquette **Invitation** et le nom que la personne s'est donné. Ce nom n'est pas vérifié : chacun peut choisir n'importe quel nom.

![Une demande de contact de « Alice » : le nom déclaré, un petit dessin d'une invitation qui arrive par un relais, le code de sécurité et l'historique](../../assets/screens/fr/request-light.png)

Ouvrez-la pour voir le code de sécurité et l'historique de la demande, puis choisissez :

- **Accepter** ajoute la personne à vos contacts et ouvre la conversation. Vous pouvez d'abord lui donner un alias. Comparez le code de sécurité de vive voix avec elle avant d'accepter.
- **Masquer** range la demande dans **Invitations**, une entrée en haut de Discussions. **Afficher dans la liste** la fait revenir.
- **Refuser** clôt la demande. Rien n'est envoyé : la personne n'est pas prévenue. Une nouvelle invitation de sa part la fera revenir.
- **Bloquer** écarte désormais ses invitations et ses messages. Elle n'est pas prévenue. Vous pourrez la débloquer dans Réglages › Contacts bloqués.

Si le nom déclaré est celui d'un de vos contacts, la demande vous prévient avec **Même nom qu'un de tes contacts**.

## Gérer un contact

Touchez un contact dans l'onglet Contacts, ou le nom en haut d'une conversation, pour ouvrir sa page.

- **Alias** : renommez le contact, pour vous seul. La touche Retour enregistre.
- **Avatar** : choisissez une photo ou un emoji. Vos appareils liés le reçoivent, pas le contact.
- **Bloquer ce contact** : ses messages ne vous parviennent plus et la conversation disparaît de vos discussions, sur tous vos appareils. La personne n'est pas prévenue, mais ses messages restent marqués comme non distribués de son côté. Pour revenir en arrière : Réglages › Contacts bloqués › **Débloquer**.
- **Supprimer ce contact** : il quitte vos contacts sur tous vos appareils. Il n'est pas prévenu, et l'historique de la conversation est conservé.

Supprimer une conversation depuis Discussions, c'est autre chose : les messages sont effacés sur tous vos appareils, et la personne reste dans vos contacts.

## Pour la suite

- [Vérifier un contact](verify.md) avec le code de sécurité.
- [Messages](messages.md) : lui écrire.
