---
title: Notifications
description: Comment un message réveille votre iPhone, ce qu'affiche une notification, ce que voient le relais et Apple, et l'arrivée des messages sans notifications.
---

Barking n'a pas de serveur de comptes qui sache qui vous êtes. Pour réveiller votre iPhone à l'arrivée d'un message, l'app dépose un jeton de réveil scellé sur les relais qui gardent vos boîtes aux lettres, et un relais de push demande à Apple de réveiller le téléphone. Le téléphone relève et déchiffre ensuite le message lui-même : la notification ne transporte aucun contenu.

> [!WARNING]
> Barking est un prototype. Il n'a fait l'objet d'aucun audit externe. Les relais voient l'adresse IP des clients qui s'y connectent, et le relais de push voit le jeton de push de votre appareil. Voir [Limites](../start/limits.md#ce-que-voit-apple-avec-les-notifications).

## Comment se passe un réveil

<!-- figure: wake-path -->

1. **L'app s'abonne.** Elle scelle le jeton de push de votre iPhone pour le relais de push et le dépose sur le nœud qui garde votre boîte aux lettres, avec l'adresse du relais de push. Le nœud ne peut pas ouvrir le jeton.
2. **Un message arrive.** Le nœud transmet le jeton scellé au relais de push, au plus une fois par minute.
3. **Apple réveille le téléphone.** Le relais de push ouvre le jeton et demande au service de push d'Apple (APNs) de réveiller votre iPhone.
4. **Le téléphone relève le message.** Barking récupère le paquet sur les relais, le déchiffre sur votre iPhone et affiche la notification.

Le détail, pour qui fait tourner un relais de push, se trouve dans [Relais de push](../server/push.md).

## Réglages › Notifications

![Réglages › Notifications dans une version sans relais de push : Notifications instantanées grisé, le lien Qui voit quoi, Notifier les invitations et les trois choix d'aperçu](../../assets/screens/fr/notifications-light.png)

- **Notifications instantanées** : activé, un nœud demande au relais de réveiller cet iPhone quand un message arrive. Désactivé, les messages arrivent à l'ouverture de l'app ou lors d'une actualisation d'iOS.
- **Notifier les invitations** : désactivé, une invitation arrive quand même dans votre liste, sans notification.
- **Aperçu** : ce qu'affiche une notification. **Nom et texte**, **Nom seulement**, ou **« Nouveau message »**. Quand le verrou de l'app est activé, une notification indique toujours « Nouveau message ». Un message éphémère n'affiche jamais son texte.

Tant que vous n'avez pas répondu à la question d'iOS, l'écran propose **Autoriser les notifications**. Si les notifications sont désactivées dans les Réglages de l'iPhone, il propose **Ouvrir les Réglages de l'iPhone**.

## Une version compilée a besoin d'un relais de push

Le relais de push est fixé à la compilation de l'app (voir [Côté app](../server/push.md#côté-app)). Une version sans relais affiche **Aucun relais de réveil dans cette version**, et les notifications instantanées restent désactivées. Les messages arrivent quand même, comme décrit ci-dessous.

## Sans notifications instantanées

L'app relève les messages :

- quand vous l'ouvrez, puis toutes les 15 secondes quand une conversation est ouverte, et toutes les 60 secondes sinon ;
- quand iOS lui accorde une actualisation en arrière-plan. L'app en demande une au plus tôt une heure plus tard ; c'est iOS qui décide du moment. Une actualisation qui trouve du nouveau affiche une seule notification, avec les mêmes règles d'aperçu.

## Qui voit quoi

**Qui voit quoi ›**, sous l'interrupteur, ouvre la carte de la page [Transparence](settings.md#transparence) sur Apple. Pour les réveils :

- **Le nœud** : une boîte aux lettres, un jeton scellé opaque et l'adresse du relais de push.
- **Le relais de push** (**Relais de réveil** dans l'app) : qu'un nœud demande de réveiller un jeton, quel nœud, quand, et si c'est pour un message ou un accusé de réception. Il voit aussi votre jeton de push une fois qu'il l'a ouvert.
- **Apple** : que votre iPhone reçoit un push Barking, quand, et si c'est pour un message ou un accusé de réception.

Aucun ne voit l'expéditeur ni le contenu. Sous la carte, **Réveils** montre l'état des réveils, les nœuds qui gardent un abonnement (un nœud qui n'a pas encore confirmé son retrait reste dans la liste jusqu'à l'expiration de l'abonnement ; un nœud que vous avez bloqué n'y est plus, même s'il peut encore garder l'abonnement jusque-là), et l'heure du dernier réveil traité.

> [!IMPORTANT]
> Un nœud qui coopère avec le relais de push ou avec Apple peut relier une boîte aux lettres à votre iPhone. Désactiver **Notifications instantanées** l'en empêche une fois que les nœuds ont retiré votre abonnement. L'app le retire lors de ses synchronisations suivantes ; un nœud qu'elle ne peut pas joindre peut le garder jusqu'à 9 jours.

## Pour la suite

- [Réglages](settings.md) : le verrou de l'app, qui masque les aperçus.
- [Limites](../start/limits.md) : ce que voient les relais.
